use crate::{dd::Dd, math::Source};
use eframe::egui::{Color32, ColorImage};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Precision {
    Auto,
    Binary64,
    DoubleDouble,
    /// High-precision reference orbit + fast f64 per-pixel deltas (Mandelbrot only).
    Perturbation,
}
/// Deepest supported span: below this f64 pixel offsets would underflow.
pub const MIN_SPAN: f64 = 1e-290;
/// Iteration cap limit (deep zooms near minibrots need hundreds of thousands).
pub const MAX_ITERATIONS: usize = 2_000_000;
thread_local! {
    /// Periodicity checking for the render running on this thread (set per worker).
    static PERIODIC: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// Squared closeness for the direct (non-perturbation) loops, tied to the pixel size so
    /// orbits merely shadowing a small minibrot's cycle are not mistaken for captured ones.
    static PERIOD_TOL: std::cell::Cell<f64> = const { std::cell::Cell::new(PERIOD_EPS) };
}
/// An orbit returning this close (squared distance) to a saved point is treated as captured by
/// a cycle: interior.
const PERIOD_EPS: f64 = 1e-26;
/// Adaptive antialiasing: corner colours within this many levels (per channel) count as flat.
const AA_TOLERANCE: u8 = 3;
/// Largest antialiasing grid (samples per axis).
pub const MAX_SAMPLES: usize = 8;
/// Deepest supported zoom beyond f64 (decades); the coordinate precision grows with it.
pub const MAX_DECADES: i64 = 300_000;
/// Below this log10 span the renderer switches to rescaled (extended-range) perturbation.
pub const DEEP_LOG10: f64 = -280.;
/// Interior check: a return counts as periodic when |Δδz|² ≤ this × |δz|² (and the cycle
/// contracts). 1e-8 (1 part in 10⁴) had no false interiors against a 1M-iteration ground truth
/// along a full-set → 1e-139 minibrot zoom; false ones appeared at 1e-4. Looser than the
/// original 1e-20, so near-boundary interior pixels stop sooner (≈10% on minibrot frames).
const INTERIOR_TOLERANCE: f64 = 1e-8;
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Palette {
    Ember,
    Spectrum,
    Grayscale,
    Ocean,
    Aurora,
    /// Saturated green / orange / magenta / cyan / gold with dark seams between them: the
    /// classic deep-zoom video look when it repeats every few dozen iterations.
    Carnival,
    /// The editable gradient in `Config::gradient`.
    Custom,
}
/// Which stored per-sample channel a colour layer reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayerSource {
    /// Smooth iteration count.
    Iteration,
    /// −log of the distance estimate in pixels (requests derivatives automatically).
    Distance,
    /// −log of the orbit-trap distance (needs an orbit trap).
    Trap,
    /// Slope direction from the distance-estimate gradient (requests derivatives automatically).
    Slope,
    /// Stripe average (Härkönen): mean of ½·sin(density·arg zₙ) + ½ over the orbit, smoothly
    /// interpolated; fine flowing stripes along the filaments.
    Stripe,
    /// Angle of z at escape (arg z / 2π + ½): a smooth hue around each escape band.
    Angle,
    /// Binary decomposition: 1 where Im z > 0 at escape, 0 otherwise (checkered bands).
    Binary,
    /// Interior: period of the attracting cycle found by the interior check (each bulb and
    /// minibrot interior its own colour). Needs "Detect interior early".
    Period,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Blend {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Add,
    Difference,
}
/// An extra colouring layer composited over the base colouring (Ultra Fractal style).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub enabled: bool,
    pub source: LayerSource,
    pub palette: Palette,
    pub gradient: Vec<Stop>,
    pub scale: f64,
    pub offset: f64,
    pub blend: Blend,
    pub opacity: f64,
}
impl Default for Layer {
    fn default() -> Self {
        Self { enabled: true, source: LayerSource::Distance, palette: Palette::Ocean, gradient: default_gradient(), scale: 0.15, offset: 0., blend: Blend::Overlay, opacity: 0.6 }
    }
}
fn blend_channel(base: f64, top: f64, mode: Blend) -> f64 {
    match mode {
        Blend::Normal => top,
        Blend::Multiply => base * top,
        Blend::Screen => 1. - (1. - base) * (1. - top),
        Blend::Overlay => if base < 0.5 { 2. * base * top } else { 1. - 2. * (1. - base) * (1. - top) },
        Blend::Add => (base + top).min(1.),
        Blend::Difference => (base - top).abs(),
    }
}
/// Composite the enabled layers over `color` for one sample.
fn apply_layers(mut color: Color32, s: &Sample, c: &Config) -> Color32 {
    for l in c.layers.iter().filter(|l| l.enabled && l.opacity > 0.) {
        let x = match l.source {
            LayerSource::Iteration => s.value,
            LayerSource::Distance => -(s.de as f64).max(1e-30).ln(),
            LayerSource::Trap => -(s.trap as f64).max(1e-300).ln(),
            LayerSource::Slope => (s.dir[1] as f64).atan2(s.dir[0] as f64) / std::f64::consts::TAU + 0.5,
            LayerSource::Stripe => s.stripe as f64,
            LayerSource::Angle => s.angle as f64 / std::f64::consts::TAU + 0.5,
            LayerSource::Binary => if s.angle > 0. { 0.5 } else { 0. },
            LayerSource::Period => (s.period as f64).ln(),
        };
        let usable = match l.source {
            LayerSource::Iteration => !s.value.is_nan(),
            LayerSource::Distance => !s.de.is_nan(),
            LayerSource::Trap => !s.trap.is_nan(),
            LayerSource::Slope => s.dir != [0.; 2],
            LayerSource::Stripe => !s.stripe.is_nan(),
            LayerSource::Angle | LayerSource::Binary => !s.angle.is_nan(),
            LayerSource::Period => s.value.is_nan() && s.period > 0.,
        };
        if !usable {
            continue;
        }
        let top = palette_lookup(l.palette, &l.gradient, (x * l.scale + l.offset).rem_euclid(1.));
        let (b, t) = ([color.r(), color.g(), color.b()], [top.r(), top.g(), top.b()]);
        let o = l.opacity.clamp(0., 1.);
        let mix = |k: usize| {
            let (bb, tt) = (b[k] as f64 / 255., t[k] as f64 / 255.);
            let v = bb * (1. - o) + blend_channel(bb, tt, l.blend) * o;
            (v.clamp(0., 1.) * 255.).round() as u8
        };
        color = Color32::from_rgb(mix(0), mix(1), mix(2));
    }
    color
}
/// Orbit-trap shape: colour by how close the orbit comes to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrapShape {
    Point,
    Circle,
    Cross,
    Line,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trap {
    pub shape: TrapShape,
    pub center: [f64; 2],
    /// Circle radius.
    pub radius: f64,
}
impl Trap {
    #[inline]
    fn distance(&self, z: [f64; 2]) -> f64 {
        let (dx, dy) = (z[0] - self.center[0], z[1] - self.center[1]);
        match self.shape {
            TrapShape::Point => dx.hypot(dy),
            TrapShape::Circle => (dx.hypot(dy) - self.radius).abs(),
            TrapShape::Cross => dx.abs().min(dy.abs()),
            TrapShape::Line => dy.abs(),
        }
    }
}
/// Orbit traps are evaluated by replaying the orbit in f64, exact for spans down to this.
pub const TRAP_MIN_SPAN: f64 = 1e-12;
/// One colour stop of a custom gradient: position 0…1 along the cycle and an sRGB colour.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stop {
    pub at: f64,
    pub rgb: [u8; 3],
}
pub fn default_gradient() -> Vec<Stop> {
    vec![
        Stop { at: 0.0, rgb: [6, 10, 40] },
        Stop { at: 0.18, rgb: [32, 107, 203] },
        Stop { at: 0.42, rgb: [237, 255, 255] },
        Stop { at: 0.64, rgb: [255, 170, 0] },
        Stop { at: 0.86, rgb: [120, 20, 60] },
    ]
}
/// Colour of a cyclic gradient at t ∈ [0, 1): stops sorted by position, wrapping from the
/// last back to the first, interpolated in linear light.
pub fn gradient_colour(stops: &[Stop], t: f64) -> Color32 {
    if stops.is_empty() {
        return Color32::BLACK;
    }
    if stops.len() == 1 {
        let c = stops[0].rgb;
        return Color32::from_rgb(c[0], c[1], c[2]);
    }
    // Usually already ordered: only copy and sort when not (this runs per sample).
    let sorted;
    let s: &[Stop] = if stops.windows(2).all(|w| w[0].at <= w[1].at) {
        stops
    } else {
        let mut v = stops.to_vec();
        v.sort_by(|a, b| a.at.total_cmp(&b.at));
        sorted = v;
        &sorted
    };
    let t = t.rem_euclid(1.);
    let n = s.len();
    // Segment [s[k], s[k+1]] (the last one wraps to s[0] + 1).
    let mut k = n - 1;
    for i in 0..n {
        if s[i].at > t {
            k = (i + n - 1) % n;
            break;
        }
    }
    let (a, b) = (s[k], s[(k + 1) % n]);
    let (start, mut end) = (a.at, b.at);
    if end <= start {
        end += 1.;
    }
    let mut x = t;
    if x < start {
        x += 1.;
    }
    let f = if end > start { ((x - start) / (end - start)).clamp(0., 1.) } else { 0. };
    let mix = |u: u8, v: u8| srgb(linear(u) * (1. - f) + linear(v) * f);
    Color32::from_rgb(mix(a.rgb[0], b.rgb[0]), mix(a.rgb[1], b.rgb[1]), mix(a.rgb[2], b.rgb[2]))
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Series approximation for perturbation renders: skip the iterations every pixel shares.
    /// Validated per frame against exact perturbation at probe points.
    pub series_approximation: bool,
    /// Slope lighting from the distance-estimate gradient (0 = off, 1 = full emboss).
    pub relief: f64,
    /// Light direction for relief, radians.
    pub light_angle: f64,
    /// Darken pixels within about one pixel of the boundary (distance estimate), 0…1.
    pub edges: f64,
    pub palette_offset: f64,
    pub log_colour: bool,
    /// Measure colour from the frame's lowest escape count, so deep frames (hundreds of
    /// thousands of iterations) use the palette's full range instead of one washed-out band.
    pub relative_colour: bool,
    /// Histogram-equalised colouring: colour by each sample's rank in the frame.
    pub histogram: bool,
    /// Custom escape-time recurrence z ← f(z, c) (empty = the built-in z² + c with deep zoom).
    /// Evaluated in f64, so custom formulas stop near span 1e-13.
    pub formula: String,
    /// Starting z for custom formulas (a critical point of f, e.g. π/2 for c·sin z).
    pub formula_z0: [f64; 2],
    /// Escape radius for custom formulas.
    pub formula_bailout: f64,
    /// Newton-style plane: the pixel is the starting z and `formula_z0` is the constant c.
    pub formula_pixel_z: bool,
    /// Also stop when z converges (|zₙ₊₁ − zₙ| < 1e-6): Newton/Nova root basins.
    pub formula_converge: bool,
    /// Deep zoom for custom formulas by perturbation (escape mode, Mandelbrot-style plane).
    pub formula_perturbation: bool,
    /// Compute on the GPU when the frame allows it (Mandelbrot, span ≥ 1e-30, built-in
    /// formula); falls back to the CPU otherwise or when no GPU is available.
    pub gpu: bool,
    /// Bilinear approximation for perturbation renders: jump stretches of the reference orbit
    /// where every pixel's δz is still linear. Replaces series approximation when on.
    pub bla: bool,
    /// Retain quadratic terms in Mandelbrot shortcuts; plain perturbation when BLA is off.
    pub quadratic_skipping: bool,
    /// Ray-marched 3D fractal (Mandelbox, Menger, Mandelbulb) instead of the escape-time image.
    pub raymarch: Option<crate::raymarch::Scene>,
    /// Iterated function system / fractal flame drawn by the chaos game, in this view's
    /// centre and span (instead of the escape-time image).
    pub ifs: Option<crate::ifs::System>,
    /// Markus–Lyapunov fractal of the logistic map in this view's (a, b) plane.
    pub lyapunov: Option<crate::lyapunov::Lyapunov>,
    /// Buddhabrot / Nebulabrot orbit-density render of this view.
    #[serde(default)]
    pub buddhabrot: Option<crate::buddhabrot::Buddhabrot>,
    /// Which orbit average the Stripe layer channel holds.
    #[serde(default)]
    pub average: Average,
    pub show_unresolved: bool,
    pub workers: usize,
    pub flight_auto_iterations: bool,
    pub enabled: bool,
    pub center: [String; 2],
    pub span: f64,
    /// Extra decades of zoom beyond f64: the true span is `span` × 10^-span_decades.
    pub span_decades: i64,
    pub iterations: usize,
    pub precision: Precision,
    pub realtime: bool,
    pub preview_width: usize,
    /// Fixed preview height in pixels; 0 = follow the panel's aspect ratio.
    pub preview_height: usize,
    pub palette: Palette,
    /// Stops of the custom gradient (used when the palette is Custom).
    pub gradient: Vec<Stop>,
    /// Orbit trap (None = off). Changing the shape or position recalculates.
    pub trap: Option<Trap>,
    /// Blend of trap colour over iteration colour (0…1) and its palette scale.
    pub trap_mix: f64,
    pub trap_scale: f64,
    /// Extra colouring layers composited over the base colouring, in order.
    pub layers: Vec<Layer>,
    /// Zoom videos: render one exponential strip and resample frames from it (see expmap.rs).
    pub exp_strip: bool,
    /// Adaptive antialiasing (3×3 and finer): compute each pixel's four corner samples first
    /// and the full grid only where they differ, so flat regions cost 4 samples.
    pub adaptive_aa: bool,
    /// Periodicity checking: stop iterating once an orbit is captured by a cycle (interior
    /// pixels), instead of running to the iteration cap.
    pub periodicity: bool,
    /// Raise the iteration cap automatically when a frame has unresolved pixels and its escape
    /// counts reach above half the cap (doubles, then re-renders).
    pub auto_iterations: bool,
    pub banded: bool,
    pub band_width: f64,
    pub palette_scale: f64,
    pub output_size: [usize; 2],
    pub supersample: usize,
    pub target: [String; 2],
    pub target_span: f64,
    pub flight_frames: usize,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            series_approximation: false,
            relief: 0.,
            light_angle: 0.8,
            edges: 0.,
            palette_offset: 0.,
            log_colour: false,
            relative_colour: false,
            histogram: false,
            formula: String::new(),
            formula_z0: [0., 0.],
            formula_bailout: 2.,
            formula_pixel_z: false,
            formula_converge: false,
            formula_perturbation: true,
            gpu: false,
            bla: true,
            quadratic_skipping: false,
            raymarch: None,
            ifs: None,
            lyapunov: None,
            buddhabrot: None,
            average: Average::Stripe,
            show_unresolved: false,
            workers: 0,
            flight_auto_iterations: true,
            enabled: false,
            center: ["-0.5".into(), "0".into()],
            span: 3.2,
            span_decades: 0,
            iterations: 1200,
            precision: Precision::Auto,
            realtime: true,
            preview_width: 560,
            preview_height: 0,
            palette: Palette::Ember,
            gradient: default_gradient(),
            trap: None,
            trap_mix: 0.8,
            trap_scale: 2.,
            layers: Vec::new(),
            exp_strip: false,
            adaptive_aa: true,
            periodicity: true,
            auto_iterations: false,
            banded: false,
            band_width: 5.,
            palette_scale: 0.025,
            output_size: [1920, 1080],
            supersample: 1,
            target: ["-0.743643887037151".into(), "0.131825904205330".into()],
            target_span: 1e-8,
            flight_frames: 180,
        }
    }
}
impl Config {
    pub fn validate(&self) -> Result<(), String> {
        for s in self.center.iter().chain(self.target.iter()) {
            crate::big::Big::parse(s, 4)?;
        }
        if !(MIN_SPAN..=20.).contains(&self.span)
            || !(MIN_SPAN..=20.).contains(&self.target_span)
            || !(0..=MAX_DECADES).contains(&self.span_decades)
            || !(1.0..=1e10).contains(&self.formula_bailout)
            || !self.formula_z0.iter().all(|x| x.is_finite())
            || (!self.formula.trim().is_empty() && crate::formula::Program::parse(&self.formula).is_err())
            || self.raymarch.as_ref().is_some_and(|s| s.validate().is_err())
            || self.ifs.as_ref().is_some_and(|s| s.validate().is_err())
            || self.lyapunov.as_ref().is_some_and(|s| s.validate().is_err())
            || self.buddhabrot.as_ref().is_some_and(|s| s.validate().is_err())
            || !(1..=MAX_ITERATIONS).contains(&self.iterations)
            || !(self.preview_width == 0 || (160..=MAX_PREVIEW_SIDE).contains(&self.preview_width))
            || !(self.preview_height == 0 || (90..=MAX_PREVIEW_SIDE).contains(&self.preview_height))
            || self.preview_width * self.preview_height > MAX_PREVIEW_PIXELS
            || !self.output_size.iter().all(|n| (32..=4096).contains(n))
            || self.output_size[0] * self.output_size[1] > 9_000_000
            || !(1..=MAX_SAMPLES).contains(&self.supersample)
            || self.workers > 256
            || !(2..=1200).contains(&self.flight_frames)
            || !(0.1..=100.).contains(&self.band_width)
            || !(1e-7..=1.).contains(&self.palette_scale)
            || !(0. ..=1.).contains(&self.relief)
            || !(0. ..=1.).contains(&self.edges)
            || !self.light_angle.is_finite()
            || !self.palette_offset.is_finite()
            || self.palette_offset.abs() > 1e6
        {
            return Err(
                "Invalid detail settings: span 1e-290…20, iterations 32…2,000,000, output ≤9MP".into(),
            );
        }
        Ok(())
    }
    /// log10 of the true span (span × 10^-span_decades).
    pub fn log10_span(&self) -> f64 {
        self.span.log10() - self.span_decades as f64
    }
    /// Frame the whole set, clearing extended depth while keeping appearance/quality.
    pub fn reset_full_view(&mut self, aspect: f64, julia: bool) {
        self.center = [if julia { "0" } else { "-0.5" }.into(), "0".into()];
        let aspect = if aspect.is_finite() && aspect > 0. { aspect } else { 1. };
        self.span = 3.5f64.max(2.5 * aspect).min(20.);
        self.span_decades = 0;
    }
    /// Set the true span from its log10, moving whole decades into `span_decades` once the
    /// span would leave the comfortable f64 range.
    pub fn set_log10_span(&mut self, l: f64) {
        let l = l.clamp(-(MAX_DECADES as f64) - 200., 20f64.log10());
        if l >= -250. {
            self.span = 10f64.powf(l);
            self.span_decades = 0;
        } else {
            let k = (-l - 200.).floor();
            self.span = 10f64.powf(l + k);
            self.span_decades = k as i64;
        }
    }
    /// The true span for display, e.g. "3.162e-250010".
    pub fn span_label(&self) -> String {
        let l = self.log10_span();
        let e = l.floor();
        format!("{:.3}e{}", 10f64.powf(l - e), e as i64)
    }
    pub fn deep(&self) -> bool {
        self.span_decades > 0
    }
    pub fn shift(&mut self, dx: f64, dy: f64) -> Result<(), String> {
        let (k, l) = (self.span_decades, self.log10_span());
        self.center = [
            crate::big::decimal_add_deep(&self.center[0], dx * self.span, k, l)?,
            crate::big::decimal_add_deep(&self.center[1], dy * self.span, k, l)?,
        ];
        Ok(())
    }
    pub fn zoom(&mut self, factor: f64, anchor: [f64; 2]) -> Result<(), String> {
        let (k, l) = (self.span_decades, self.log10_span());
        let next = (l + factor.log10()).clamp(-(MAX_DECADES as f64) - 200., 20f64.log10());
        // Offset in units of 10^-k: span·(1 − next/current).
        let change = self.span * (1. - 10f64.powf(next - l));
        self.center = [
            crate::big::decimal_add_deep(&self.center[0], anchor[0] * change, k, next)?,
            crate::big::decimal_add_deep(&self.center[1], anchor[1] * change, k, next)?,
        ];
        self.set_log10_span(next);
        Ok(())
    }
}
/// a + (b − a)·t on decimal coordinate strings, without losing their precision.
pub fn lerp_decimal(a: &str, b: &str, t: f64, span: f64) -> Result<String, String> {
    crate::big::decimal_lerp(a, b, t, span)
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub sphere: Option<crate::sphere::Camera>,
    /// Log-polar band of an exponential strip (zoom videos): see `ExpBand`.
    #[serde(default)]
    pub exp_band: Option<ExpBand>,
    #[serde(default)]
    pub sieve: Option<Source>,
    pub config: Config,
    pub size: [usize; 2],
    pub julia: Option<[f64; 2]>,
    pub samples: usize,
}
/// Log-polar pixel mapping for one band of an exponential strip: column x is the angle
/// θ₀ + θ_span·x/w, row y the radius span·exp(log_inner·y/h) (row 0 = outer edge = span).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExpBand {
    pub log_inner: f64,
    pub theta0: f64,
    pub theta_span: f64,
}
impl Request {
    pub fn offset(&self, x:f64, y:f64) -> [f64;2] {
        let [w,h]=self.size;
        if let Some(b) = &self.exp_band {
            let th = b.theta0 + b.theta_span * x / w as f64;
            let m = (b.log_inner * y / h as f64).exp();
            return [m * th.cos(), m * th.sin()];
        }
        if let Some(camera)=&self.sphere {
            let uv=camera.uv(x/w as f64*2.-1.,1.-y/h as f64*2.,w as f64/h as f64);
            [uv[0]-0.5,(0.5-uv[1])*0.5]
        } else { [x/w as f64-0.5,(0.5-y/h as f64)*h as f64/w as f64] }
    }
    pub fn precision(&self) -> Precision {
        match self.config.precision {
            // Perturbation is both faster and deeper than double-double, but its rebasing
            // scheme relies on z₀ = 0, so Julia sets keep double-double.
            _ if !self.config.formula.trim().is_empty() => Precision::Binary64,
            _ if self.julia.is_none() && self.config.deep() => Precision::Perturbation,
            Precision::Auto if self.julia.is_none() && self.config.span < 1e-10 => Precision::Perturbation,
            Precision::Auto if self.config.span < 1e-8 => Precision::DoubleDouble,
            Precision::Auto => Precision::Binary64,
            Precision::Perturbation if self.julia.is_some() => Precision::DoubleDouble,
            x => x,
        }
    }
    pub fn coordinate(&self, x: f64, y: f64) -> Result<[Dd; 2], String> {
        let [w, h] = self.size;
        if w == 0 || h == 0 || !x.is_finite() || !y.is_finite() {
            return Err("Invalid pixel coordinate".into());
        }
        let offset=self.offset(x,y);
        Ok([Dd::parse(&self.config.center[0])?+Dd::from(offset[0]*self.config.span),Dd::parse(&self.config.center[1])?+Dd::from(offset[1]*self.config.span)])
    }
}
pub struct Frame {
    pub ifs_backend: Option<&'static str>,
    /// Iterations skipped by series approximation (0 when unused).
    pub skipped: usize,
    pub request: Request,
    pub image: ColorImage,
    pub unresolved: usize,
    pub escaped_iterations: Option<[usize; 2]>,
    /// Retained calculation results for instant recolouring (None for very large frames).
    pub field: Option<std::sync::Arc<Field>>,
    /// Per-pixel structure key in 0…1 (IFS address colour; −1 = empty), for effects that
    /// follow the fractal's structure.
    pub key: Option<std::sync::Arc<Vec<f32>>>,
    pub elapsed: f64,
}
impl Frame {
    pub fn diagnostics(&self) -> serde_json::Value {
        let samples = self.request.size[0] * self.request.size[1]
            * self.request.samples * self.request.samples;
        serde_json::json!({
            "ifs_backend": self.ifs_backend,
            "log10_span": self.request.config.log10_span(),
            "center": self.request.config.center,
            "iteration_cap": self.request.config.iterations,
            "precision": self.request.precision(),
            "method": if self.request.config.log10_span() < DEEP_LOG10 { "extended_perturbation" } else { "ordinary" },
            "size": self.request.size, "samples": samples,
            "skipped_iterations": self.skipped, "unresolved_samples": self.unresolved,
            "unresolved_fraction": self.unresolved as f64 / samples as f64,
            "relief": self.request.config.relief, "edges": self.request.config.edges,
            "escaped_iterations": self.escaped_iterations,
            "uniform_image": self.image.pixels.iter().all(|p| *p == self.image.pixels[0]),
            "elapsed_seconds": self.elapsed
        })
    }
}
/// One persistent JSONL sidecar per export attempt, including failures and cancellation.
pub struct DiagnosticsLog {
    file: std::fs::File,
    pub path: std::path::PathBuf,
}
impl DiagnosticsLog {
    pub fn create(destination: &std::path::Path) -> Result<Self, String> {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos();
        let path = destination.with_extension(format!("{stamp}.frames.jsonl"));
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| e.to_string())?;
        let mut log = Self { file, path };
        log.write(serde_json::json!({"event":"start", "schema":1, "destination":destination}))?;
        Ok(log)
    }
    pub fn write(&mut self, value: serde_json::Value) -> Result<(), String> {
        use std::io::Write;
        serde_json::to_writer(&mut self.file, &value).map_err(|e| e.to_string())?;
        self.file.write_all(b"\n").map_err(|e| e.to_string())?;
        self.file.flush().map_err(|e| e.to_string())
    }
    pub fn render(&mut self, request: Request, frame: usize, panel: usize, cancel: &AtomicBool) -> Result<Frame, String> {
        self.write(serde_json::json!({"event":"frame_start", "frame":frame,"panel":panel,"request":request}))?;
        let result = render(request, cancel, &AtomicUsize::new(0));
        let value = match &result {
            Ok(f) => serde_json::json!({"event":"panel_rendered","frame":frame,"panel":panel,"diagnostics":f.diagnostics()}),
            Err(e) => serde_json::json!({"event":"panel_error","frame":frame,"panel":panel,"error":e}),
        };
        self.write(value)?;
        result
    }
    pub fn finish(&mut self, result: Result<String, String>) -> Result<String, String> {
        self.write(serde_json::json!({"event":"finish","result":result}))?;
        let suffix = format!("; diagnostics: {}", self.path.display());
        result.map(|s| s + &suffix).map_err(|s| s + &suffix)
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Inspection {
    pub coordinate: [String; 2],
    pub iteration: usize,
    pub escaped: bool,
    pub iteration_cap: usize,
    pub distance_estimate: Option<f64>,
}
pub fn inspect_point(request: &Request, x: f64, y: f64) -> Result<Inspection, String> {
    let [cx, cy] = request.coordinate(x, y)?;
    let stop = AtomicBool::new(false);
    let (n, r, escaped) = escape(
        cx,
        cy,
        request.config.iterations,
        request.precision(),
        request.julia,
        &stop,
    )
    .ok_or("Inspection cancelled")?;
    let (mut a, mut b, c, d, mut derivative) = if let Some(c) = request.julia {
        (
            cx,
            cy,
            Dd::from(c[0]),
            Dd::from(c[1]),
            num_complex::Complex64::new(1., 0.),
        )
    } else {
        (
            Dd::from(0.),
            Dd::from(0.),
            cx,
            cy,
            num_complex::Complex64::new(0., 0.),
        )
    };
    let mut distance_r = r;
    if escaped {
        for step in 0..n + 12 {
            distance_r = (a * a + b * b).value();
            if step >= n && distance_r > 1e12 {
                break;
            }
            derivative = 2. * num_complex::Complex64::new(a.value(), b.value()) * derivative
                + if request.julia.is_none() { 1. } else { 0. };
            let next = a * a - b * b + c;
            b = Dd::from(2.) * a * b + d;
            a = next;
            distance_r = (a * a + b * b).value();
        }
    }
    let norm = derivative.norm();
    let distance =
        (if request.julia.is_none() { 1. } else { 0.5 }) * distance_r.sqrt() * distance_r.ln()
            / norm;
    Ok(Inspection {
        coordinate: [cx.decimal(), cy.decimal()],
        iteration: n,
        escaped,
        iteration_cap: request.config.iterations,
        distance_estimate: if escaped && distance.is_finite() && distance >= 0. {
            Some(distance)
        } else {
            None
        },
    })
}
fn obvious_interior(x: f64, y: f64) -> bool {
    let q = (x - 0.25).powi(2) + y * y;
    x.abs() < 2.
        && y.abs() < 2.
        && (q * (q + x - 0.25) < 0.25 * y * y - 1e-12 || (x + 1.).powi(2) + y * y < 0.0625 - 1e-12)
}
pub fn escape(
    x: Dd,
    y: Dd,
    limit: usize,
    precision: Precision,
    julia: Option<[f64; 2]>,
    cancel: &AtomicBool,
) -> Option<(usize, f64, bool)> {
    orbit(x, y, limit, precision, julia, cancel, false).map(|(n, r, e, _, _)| (n, r, e))
}
/// Iterate one point. With `track`, also returns the derivative dz/dc (Mandelbrot) or dz/dz₀
/// (Julia), used only for shading; it never affects the escape count.
fn orbit(
    x: Dd,
    y: Dd,
    limit: usize,
    precision: Precision,
    julia: Option<[f64; 2]>,
    cancel: &AtomicBool,
    track: bool,
) -> Option<(usize, f64, bool, [f64; 2], [f64; 2])> {
    if julia.is_none() && obvious_interior(x.value(), y.value()) {
        // Period-2 bulb or main cardioid (period 1), reported like a detected cycle.
        let (cx, cy) = (x.value(), y.value());
        let period = if (cx + 1.) * (cx + 1.) + cy * cy < 1. / 16. { 2. } else { 1. };
        return Some((limit, -period, false, [0.; 2], [0.; 2]));
    }
    let add = if julia.is_none() { 1. } else { 0. };
    let mut der = if julia.is_none() { [0., 0.] } else { [1., 0.] };
    let step_der = |der: &mut [f64; 2], a: f64, b: f64| {
        if track {
            *der = [2. * (a * der[0] - b * der[1]) + add, 2. * (a * der[1] + b * der[0])];
        }
    };
    if precision == Precision::DoubleDouble {
        let (mut a, mut b, c, d) = if let Some(c) = julia {
            (x, y, Dd::from(c[0]), Dd::from(c[1]))
        } else {
            (Dd::from(0.), Dd::from(0.), x, y)
        };
        let radius = julia.map(|c| c[0].hypot(c[1]).max(2.)).unwrap_or(2.);
        let periodic = PERIODIC.with(|p| p.get());
        let (mut saved, mut next_save, mut gain, mut saved_n) = ([Dd::from(f64::NAN); 2], 16usize, 1f64, 0usize);
        let tol = PERIOD_TOL.with(|p| p.get());
        for n in 0..limit {
            if n % 32 == 0 && cancel.load(Ordering::Relaxed) {
                return None;
            }
            let aa = a * a;
            let bb = b * b;
            let r = (aa + bb).value();
            if ((aa + bb) - Dd::from(radius * radius)).value() > 0. {
                return Some((n, r, true, [a.value(), b.value()], der));
            }
            if periodic {
                let (ex, ey) = ((a - saved[0]).value(), (b - saved[1]).value());
                if ex * ex + ey * ey < tol && gain < 1. {
                    return Some((limit, -((n - saved_n) as f64), false, [a.value(), b.value()], der));
                }
                gain = (gain * 4. * r).min(1e200);
                if n >= next_save {
                    saved = [a, b];
                    saved_n = n;
                    next_save = n * 2;
                    gain = 1.;
                }
            }
            step_der(&mut der, a.value(), b.value());
            b = Dd::from(2.) * a * b + d;
            a = aa - bb + c;
        }
        let r = (a * a + b * b).value();
        Some((
            limit,
            r,
            ((a * a + b * b) - Dd::from(radius * radius)).value() > 0.,
            [a.value(), b.value()],
            der,
        ))
    } else {
        let (mut a, mut b, c, d) = if let Some(c) = julia {
            (x.value(), y.value(), c[0], c[1])
        } else {
            (0., 0., x.value(), y.value())
        };
        let radius = julia.map(|c| c[0].hypot(c[1]).max(2.)).unwrap_or(2.);
        let periodic = PERIODIC.with(|p| p.get());
        let (mut saved, mut next_save, mut gain, mut saved_n) = ([f64::NAN; 2], 16usize, 1f64, 0usize);
        let tol = PERIOD_TOL.with(|p| p.get());
        for n in 0..limit {
            if n % 32 == 0 && cancel.load(Ordering::Relaxed) {
                return None;
            }
            let r = a * a + b * b;
            if r > radius * radius {
                return Some((n, r, true, [a, b], der));
            }
            if periodic {
                let (ex, ey) = (a - saved[0], b - saved[1]);
                if ex * ex + ey * ey < tol && gain < 1. {
                    return Some((limit, -((n - saved_n) as f64), false, [a, b], der));
                }
                gain = (gain * 4. * r).min(1e200);
                if n >= next_save {
                    saved = [a, b];
                    saved_n = n;
                    next_save = n * 2;
                    gain = 1.;
                }
            }
            step_der(&mut der, a, b);
            let next = a * a - b * b + c;
            b = 2. * a * b + d;
            a = next;
        }
        let r = a * a + b * b;
        Some((limit, r, r > radius * radius, [a, b], der))
    }
}
pub(crate) fn shade(n: usize, r: f64, escaped: bool, c: &Config) -> Color32 {
    palette_colour(if escaped { smooth_value(n, r) } else { f64::NAN }, c)
}
/// Continuous (smooth) iteration count at escape.
fn smooth_value(n: usize, r: f64) -> f64 {
    let value = n as f64 + 1. - (0.5 * r.max(4.).ln()).ln() / std::f64::consts::LN_2;
    if value.is_finite() { value } else { n as f64 }
}
/// Palette colour for a smooth iteration value (NaN = unresolved).
fn palette_colour(value: f64, c: &Config) -> Color32 {
    if value.is_nan() {
        return if c.show_unresolved {
            Color32::from_rgb(245, 55, 170)
        } else {
            Color32::from_rgb(7, 8, 19)
        };
    }
    let mut value = value;
    if c.banded {
        value = (value / c.band_width).floor() * c.band_width;
    }
    if c.log_colour {
        value = value.max(0.).ln_1p() * 16.;
    }
    let t = (value * c.palette_scale + c.palette_offset).rem_euclid(1.);
    palette_lookup(c.palette, &c.gradient, t)
}
/// Colour at position t ∈ [0, 1) of a palette.
fn palette_lookup(palette: Palette, gradient: &[Stop], t: f64) -> Color32 {
    match palette {
        Palette::Custom => gradient_colour(gradient, t),
        Palette::Spectrum => eframe::egui::ecolor::Hsva::new(t as f32, 0.75, 0.95, 1.).into(),
        Palette::Grayscale => {
            let v = (t * 255.) as u8;
            Color32::from_rgb(v, v, v)
        }
        Palette::Carnival => {
            // Six vivid hues; each fades to a dark seam at its ends, which reads as relief-like
            // banding (the look of deep-zoom videos made in Kalles Fraktaler / Ultra Fractal).
            const HUES: [[f64; 3]; 6] = [
                [40., 230., 90.],
                [255., 150., 20.],
                [235., 40., 190.],
                [30., 210., 245.],
                [255., 230., 60.],
                [140., 70., 255.],
            ];
            let u = t * 6.;
            let k = (u.floor() as usize).min(5);
            let f = u - k as f64;
            let shade = (std::f64::consts::PI * f).sin().powf(0.35);
            let next = HUES[(k + 1) % 6];
            let rgb: [u8; 3] = std::array::from_fn(|i| ((HUES[k][i] * (1. - f * 0.35) + next[i] * f * 0.35) * (0.08 + 0.92 * shade)) as u8);
            Color32::from_rgb(rgb[0], rgb[1], rgb[2])
        }
        Palette::Ember | Palette::Ocean | Palette::Aurora => {
            let stops = match palette {
                Palette::Ocean => [
                    [8., 12., 40.],
                    [20., 55., 115.],
                    [30., 160., 205.],
                    [210., 240., 235.],
                    [255., 218., 140.],
                    [125., 65., 30.],
                    [8., 12., 40.],
                ],
                Palette::Aurora => [
                    [15., 8., 35.],
                    [75., 30., 130.],
                    [180., 65., 150.],
                    [90., 210., 195.],
                    [230., 255., 235.],
                    [30., 95., 85.],
                    [15., 8., 35.],
                ],
                _ => [
                    [14., 9., 34.],
                    [101., 18., 12.],
                    [161., 68., 65.],
                    [202., 134., 109.],
                    [255., 241., 180.],
                    [117., 34., 16.],
                    [14., 9., 34.],
                ],
            };
            let u = t * 6.;
            let k = (u.floor() as usize).min(5);
            let f = u - k as f64;
            let rgb: [u8; 3] =
                std::array::from_fn(|i| (stops[k][i] * (1. - f) + stops[k + 1][i] * f) as u8);
            Color32::from_rgb(rgb[0], rgb[1], rgb[2])
        }
    }
}
/// Per-sample geometry from the escape value `z` and derivative `der` (in units where
/// `pixel` is the pixel size): the unit slope direction u/|u| (u = z/dz) and the distance
/// estimate in pixels. Zeros/NaN when unavailable.
fn geometry(z: [f64; 2], der: [f64; 2], pixel: f64, julia: bool) -> ([f32; 2], f32) {
    let (zr, dr) = (z[0].hypot(z[1]), der[0].hypot(der[1]));
    if !(dr.is_finite() && dr > 0. && zr > 1.) {
        return ([0.; 2], f32::NAN);
    }
    // Normal from u = z / dz (Milton/Quilez slope lighting).
    let den = der[0] * der[0] + der[1] * der[1];
    let u = [(z[0] * der[0] + z[1] * der[1]) / den, (z[1] * der[0] - z[0] * der[1]) / den];
    let ul = u[0].hypot(u[1]);
    let dir = if ul.is_finite() && ul > 0. { [(u[0] / ul) as f32, (u[1] / ul) as f32] } else { [0.; 2] };
    let de = (if julia { 0.5 } else { 1. }) * zr * zr.ln() / dr;
    (dir, (de / pixel.max(1e-300)) as f32)
}
/// Apply relief lighting and boundary darkening to an escaped sample's colour.
fn light(color: Color32, dir: [f32; 2], de: f32, c: &Config) -> Color32 {
    if (c.relief <= 0. && c.edges <= 0.) || de.is_nan() {
        return color;
    }
    let mut k = 1.;
    if c.relief > 0. && dir != [0.; 2] {
        let (s, co) = c.light_angle.sin_cos();
        let h = 1.5;
        let lit = ((dir[0] as f64 * co + dir[1] as f64 * s + h) / (1. + h)).clamp(0., 1.);
        k *= 1. - c.relief + c.relief * (0.25 + 1.1 * lit);
    }
    if c.edges > 0. {
        let t = (de as f64).clamp(0., 4.) / 4.;
        k *= 1. - c.edges * (1. - t.sqrt());
    }
    let s = |v: u8| srgb(linear(v) * k.max(0.));
    Color32::from_rgb(s(color.r()), s(color.g()), s(color.b()))
}
/// Everything colouring needs from one sample, kept so palettes and lighting can change
/// without iterating again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    /// Smooth iteration count; NaN when unresolved.
    pub value: f64,
    pub dir: [f32; 2],
    /// Distance estimate in pixels; NaN when not tracked.
    pub de: f32,
    /// Closest approach of the orbit to the orbit trap; NaN without a trap.
    pub trap: f32,
    /// Stripe average in [0, 1]; NaN unless a Stripe layer asked for it.
    pub stripe: f32,
    /// arg z at escape in [−π, π]; NaN for unresolved samples.
    pub angle: f32,
    /// Interior: length of the attracting cycle detected (0 when unknown or escaped).
    pub period: f32,
}
/// Per-sample calculation results of a frame (row-major, `samples`² per pixel).
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub size: [usize; 2],
    pub samples: usize,
    /// Whether derivatives were tracked (relief/edges need them).
    pub tracked: bool,
    pub data: Vec<Sample>,
}
/// Auto iterations: the new cap for a finished frame, or None to keep it. Doubles while some
/// pixels are unresolved and escapes reach above half the cap (detail is still being cut off).
pub fn auto_cap(frame: &Frame) -> Option<usize> {
    let cap = frame.request.config.iterations;
    let [_, hi] = frame.escaped_iterations?;
    (frame.unresolved > 0 && hi * 2 > cap && cap < MAX_ITERATIONS).then(|| (cap * 2).min(MAX_ITERATIONS))
}
/// A quick preview of `request`: a quarter of the resolution, one sample per pixel.
pub fn coarse(request: &Request) -> Request {
    let mut r = request.clone();
    r.size = [(r.size[0] / 4).max(1), (r.size[1] / 4).max(1)];
    r.samples = 1;
    r
}
/// Fields above this many samples are not retained (≈24 bytes each).
pub const MAX_FIELD_SAMPLES: usize = 4_200_000;
fn colour_pixel(samples: &[Sample], c: &Config, base: f64) -> Color32 {
    let mut rgb = [0f64; 3];
    for s in samples {
        let mut color = palette_colour(s.value - base, c);
        if c.trap.is_some() && !s.trap.is_nan() && !s.value.is_nan() {
            // Trap colour: palette position from −log of the closest approach.
            let v = -(s.trap as f64).max(1e-300).ln() * c.trap_scale / c.palette_scale.max(1e-9);
            let tc = palette_colour(v, c);
            let m = c.trap_mix.clamp(0., 1.);
            let mix = |a: u8, b: u8| srgb(linear(a) * (1. - m) + linear(b) * m);
            color = Color32::from_rgb(mix(color.r(), tc.r()), mix(color.g(), tc.g()), mix(color.b(), tc.b()));
        }
        // Layers colour escaped samples; a Period layer also colours the interior.
        if !c.layers.is_empty() && (!s.value.is_nan() || s.period > 0.) {
            color = apply_layers(color, s, c);
        }
        let color = light(color, s.dir, s.de, c);
        rgb[0] += linear(color.r());
        rgb[1] += linear(color.g());
        rgb[2] += linear(color.b());
    }
    let count = samples.len().max(1) as f64;
    Color32::from_rgb(srgb(rgb[0] / count), srgb(rgb[1] / count), srgb(rgb[2] / count))
}
/// Write a field as a 3-channel 32-bit float PFM (smooth iteration, distance estimate in
/// pixels, orbit-trap distance; sub-samples averaged, −1 where unresolved/unavailable) plus a
/// JSON sidecar describing the view. Returns the PFM path.
pub fn export_field(field: &Field, cfg: &Config, path: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let [w, h] = field.size;
    let per = field.samples * field.samples;
    let mut bytes = format!("PF
{w} {h}
-1.0
").into_bytes();
    let avg = |v: &mut dyn Iterator<Item = f32>| {
        let (mut sum, mut n) = (0f64, 0);
        for x in v {
            if x.is_finite() {
                sum += x as f64;
                n += 1;
            }
        }
        if n == 0 { -1f32 } else { (sum / n as f64) as f32 }
    };
    // PFM rows run bottom to top.
    for y in (0..h).rev() {
        for x in 0..w {
            let s = &field.data[(y * w + x) * per..(y * w + x + 1) * per];
            for ch in [avg(&mut s.iter().map(|s| s.value as f32)), avg(&mut s.iter().map(|s| s.de)), avg(&mut s.iter().map(|s| s.trap))] {
                bytes.extend_from_slice(&ch.to_le_bytes());
            }
        }
    }
    let pfm = path.with_extension("pfm");
    std::fs::write(&pfm, bytes).map_err(|e| format!("Writing {}: {e}", pfm.display()))?;
    let meta = serde_json::json!({
        "format": "PFM, little-endian, rows bottom-to-top",
        "channels": ["smooth iteration (-1 = unresolved)", "distance estimate in pixels (-1 = not tracked)", "orbit-trap distance (-1 = no trap)"],
        "size": field.size,
        "samples_per_axis": field.samples,
        "center": cfg.center,
        "span": cfg.span_label(),
        "iterations": cfg.iterations,
        "formula": cfg.formula,
    });
    std::fs::write(path.with_extension("json"), serde_json::to_string_pretty(&meta).unwrap()).map_err(|e| e.to_string())?;
    Ok(pfm)
}
/// Colour a retained field with (possibly changed) colouring settings.
pub fn colour_field(field: &Field, c: &Config) -> ColorImage {
    let per = field.samples * field.samples;
    if c.histogram {
        // Histogram equalisation: replace each value by its rank among the frame's escaped
        // samples, so the palette spans the frame evenly (one cycle over the full range).
        let mut sorted: Vec<f64> = field.data.iter().map(|s| s.value).filter(|v| !v.is_nan()).collect();
        if sorted.len() > 400_000 {
            let k = sorted.len() / 200_000;
            sorted = sorted.into_iter().step_by(k).collect();
        }
        sorted.sort_by(|a, b| a.total_cmp(b));
        let n = sorted.len().max(1) as f64;
        let scale = c.palette_scale.max(1e-9);
        let mapped: Vec<Sample> = field
            .data
            .iter()
            .map(|s| {
                let value = if s.value.is_nan() { f64::NAN } else { sorted.partition_point(|&x| x < s.value) as f64 / n / scale };
                Sample { value, ..*s }
            })
            .collect();
        let pixels: Vec<Color32> = mapped.chunks(per).map(|s| colour_pixel(s, c, 0.)).collect();
        return ColorImage::new(field.size, pixels);
    }
    let base = if c.relative_colour { field.data.iter().map(|s| s.value).filter(|v| !v.is_nan()).fold(f64::INFINITY, f64::min) } else { 0. };
    let base = if base.is_finite() { base } else { 0. };
    let pixels: Vec<Color32> = field.data.chunks(per).map(|s| colour_pixel(s, c, base)).collect();
    ColorImage::new(field.size, pixels)
}
/// True when `b` differs from `a` only in colouring settings that a retained field of `a`
/// can reproduce (palette, banding, scale/offset, log colour, unresolved marking, and
/// relief/edges/light while derivative tracking stays the same).
fn needs_derivatives(c: &Config) -> bool {
    c.relief > 0. || c.edges > 0. || c.layers.iter().any(|l| l.enabled && matches!(l.source,LayerSource::Distance|LayerSource::Slope))
}
pub fn colour_only_change(a: &Request, b: &Request) -> bool {
    if needs_derivatives(&a.config) != needs_derivatives(&b.config) {
        return false;
    }
    // Stripe values are only computed when a Stripe layer asks for them.
    let stripe = |c: &Config| c.layers.iter().any(|l| l.enabled && l.source == LayerSource::Stripe);
    if stripe(&a.config) != stripe(&b.config) || stripe(&a.config) && a.config.average != b.config.average {
        return false;
    }
    let mut x = b.clone();
    let (s, d) = (&a.config, &mut x.config);
    d.palette = s.palette;
    d.gradient = s.gradient.clone();
    d.trap_mix = s.trap_mix;
    d.trap_scale = s.trap_scale;
    d.layers = s.layers.clone();
    d.palette_offset = s.palette_offset;
    d.palette_scale = s.palette_scale;
    d.banded = s.banded;
    d.band_width = s.band_width;
    d.log_colour = s.log_colour;
    d.relative_colour = s.relative_colour;
    d.histogram = s.histogram;
    d.show_unresolved = s.show_unresolved;
    d.relief = s.relief;
    d.light_angle = s.light_angle;
    d.edges = s.edges;
    x == *a
}
/// High-precision reference orbit Z₀ = 0, Zₙ₊₁ = Zₙ² + C at the view centre, stored as f64.
/// Stops after the first |Z| > 2 (that value is kept) or at `limit`.
pub fn reference_orbit(center: &[String; 2], span: f64, limit: usize, cancel: &AtomicBool) -> Result<Vec<[f64; 2]>, String> {
    reference_orbit_log(center, span.log10(), limit, cancel)
}
/// As `reference_orbit`, with the span given as log10. When the orbit repeats exactly (an
/// exactly representable preperiodic centre such as c = i), the cycle is extended without
/// further arbitrary-precision work, which makes any depth affordable there.
pub fn reference_orbit_log(center: &[String; 2], log10_span: f64, limit: usize, cancel: &AtomicBool) -> Result<Vec<[f64; 2]>, String> {
    Ok(reference_orbit_ext(center, log10_span, limit, cancel)?.0)
}
/// Reference values below this magnitude are also kept in extended range (they would
/// underflow or lose precision as f64): (index, value).
pub const TINY: f64 = 1e-290;
const TINY_LOG2: f64 = -963.3;
/// As `reference_orbit_log`, also returning the reference values smaller than `TINY` exactly
/// in extended range. Near a deep minibrot's nucleus Zₙ can be far below f64's range.
pub fn reference_orbit_ext(center: &[String; 2], log10_span: f64, limit: usize, cancel: &AtomicBool) -> Result<(Vec<[f64; 2]>, Vec<(usize, Fx)>), String> {
    let mut tiny = vec![];
    let z = reference_orbit_inner(center, log10_span, limit, cancel, &mut tiny)?;
    Ok((z, tiny))
}
fn reference_orbit_inner(center: &[String; 2], log10_span: f64, limit: usize, cancel: &AtomicBool, tiny: &mut Vec<(usize, Fx)>) -> Result<Vec<[f64; 2]>, String> {
    use crate::big::Big;
    let n = crate::big::limbs_for_log10(log10_span);
    let (cr, ci) = (Big::parse(&center[0], n)?, Big::parse(&center[1], n)?);
    let (mut zr, mut zi) = (Big::zero(), Big::zero());
    let mut out = Vec::with_capacity(limit.min(1 << 16) + 1);
    // Exact orbit values kept for a short window to spot exact cycles.
    let mut seen: Vec<(Big, Big)> = vec![];
    for k in 0..=limit {
        if k % 256 == 0 && cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let z = [zr.to_f64(), zi.to_f64()];
        if k < 64 {
            if let Some(j) = seen.iter().position(|(a, b)| a.same(&zr) && b.same(&zi)) {
                let p = k - j;
                while out.len() <= limit {
                    out.push(out[out.len() - p]);
                }
                return Ok(out);
            }
            seen.push((zr.clone(), zi.clone()));
        }
        if k > 0 && z[0].abs().max(z[1].abs()) < TINY {
            tiny.push((k, Fx::from_parts(zr.to_floatexp(), zi.to_floatexp())));
        }
        out.push(z);
        if z[0] * z[0] + z[1] * z[1] > 4. {
            break;
        }
        // Two products: zr² − zi² = (zr + zi)(zr − zi).
        let sq = zr.add(&zi, n).mul(&zr.sub(&zi, n), n);
        let ri = zr.mul(&zi, n);
        zr = sq.add(&cr, n);
        zi = ri.add(&ri, n).add(&ci, n);
    }
    Ok(out)
}
/// Iterate one pixel by perturbation around the reference orbit, with rebasing (Zhuoran):
/// whenever |z| < |δz| or the reference runs out, continue from the start of the reference.
/// Returns the same tuple as `orbit`, with the classic radius-2 escape test on the full z.
type Cx = [f64; 2];
#[path = "quadratic_skip.rs"]
pub(crate) mod quadratic;
#[cfg(test)]
#[path = "normal_form_research.rs"]
mod normal_form_research;

/// One fixed-centre sequence, reserving reference precision for its deepest frame.
/// Span-dependent shortcut validity tables are rebuilt for each frame.
pub struct ReferenceCache {
    deepest_log10: f64,
    entry: Option<ReferenceEntry>,
    table: Option<(usize, f64, bool, Arc<Bla>)>,
    gpu_shortcuts: Option<crate::gpu::ShortcutTable>,
    pub builds: usize,
    pub hits: usize,
}
struct ReferenceEntry {
    center: [String; 2],
    limbs: usize,
    iterations: usize,
    orbit: Arc<Vec<Cx>>,
    tiny: Arc<Vec<(usize, Fx)>>,
}
impl ReferenceCache {
    pub fn new(deepest_log10: f64) -> Self {
        Self { deepest_log10, entry: None, table: None, gpu_shortcuts: None, builds: 0, hits: 0 }
    }
    fn reference(&mut self, cfg: &Config, cancel: &AtomicBool) -> Result<(Arc<Vec<Cx>>, Arc<Vec<(usize, Fx)>>), String> {
        let log10 = self.deepest_log10.min(cfg.log10_span());
        let limbs = crate::big::limbs_for_log10(log10);
        if let Some(e) = &self.entry {
            if e.center == cfg.center && e.limbs >= limbs && e.iterations >= cfg.iterations {
                if cancel.load(Ordering::Relaxed) { return Err("Cancelled".into()); }
                self.hits += 1;
                return Ok((e.orbit.clone(), e.tiny.clone()));
            }
        }
        let (orbit, tiny) = reference_orbit_ext(&cfg.center, log10, cfg.iterations, cancel)?;
        let (orbit, tiny) = (Arc::new(orbit), Arc::new(tiny));
        self.entry = Some(ReferenceEntry { center: cfg.center.clone(), limbs, iterations: cfg.iterations, orbit: orbit.clone(), tiny: tiny.clone() });
        self.table = None;
        self.gpu_shortcuts = None;
        self.builds += 1;
        Ok((orbit, tiny))
    }
    fn table(&mut self, zr: &[Cx], cmax: f64, quadratic: bool, cancel: &AtomicBool) -> Option<Arc<Bla>> {
        if let Some((len, radius, q, table)) = &self.table {
            if *len == zr.len() && *radius >= cmax && *radius <= cmax*4. && *q == quadratic { return Some(table.clone()); }
        }
        let mut table = Bla::build(zr,cmax,cancel)?;
        if quadratic { table.quadratic = self::quadratic::Quadratic::build(zr,cmax,1e-18,cancel); }
        let table = Arc::new(table);
        self.table = Some((zr.len(),cmax,quadratic,table.clone()));
        Some(table)
    }
}
fn cmul(a: Cx, b: Cx) -> Cx {
    [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
}
fn cadd(a: Cx, b: Cx) -> Cx {
    [a[0] + b[0], a[1] + b[1]]
}
fn cscale(a: Cx, k: f64) -> Cx {
    [a[0] * k, a[1] * k]
}
/// Scale the components directly: 2^e alone may underflow although a * 2^e does not.
fn cscale_pow2(a: Cx, e: i64) -> Cx {
    [crate::big::ldexp(a[0], e), crate::big::ldexp(a[1], e)]
}
fn cabs(a: Cx) -> f64 {
    a[0].hypot(a[1])
}
/// Complex number with an extended binary exponent: m·2^e, max(|re|, |im|) ∈ [1, 2) (or zero).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fx {
    m: Cx,
    e: i64,
}
const FX0: Fx = Fx { m: [0., 0.], e: 0 };
impl Fx {
    #[inline]
    fn norm(self) -> Fx {
        let a = self.m[0].abs().max(self.m[1].abs());
        if a == 0. || !a.is_finite() {
            return if a == 0. { FX0 } else { self };
        }
        // Exponent from the bits: exact and cheaper than log2.
        let k = ((a.to_bits() >> 52) & 0x7ff) as i64 - 1023;
        if k == -1023 {
            // Subnormal mantissa: renormalise the slow way.
            let k = a.log2().floor() as i64;
            return Fx { m: cscale_pow2(self.m, -k), e: self.e + k };
        }
        let s = f64::from_bits(((1023 - k) as u64) << 52);
        Fx { m: [self.m[0] * s, self.m[1] * s], e: self.e + k }
    }
    pub fn from_c(c: Cx) -> Fx {
        Fx { m: c, e: 0 }.norm()
    }
    /// From the real and imaginary parts as (mantissa, binary exponent) pairs.
    pub fn from_parts(re: (f64, i64), im: (f64, i64)) -> Fx {
        let e = match (re.0 == 0., im.0 == 0.) {
            (true, true) => return FX0,
            (true, false) => im.1,
            (false, true) => re.1,
            _ => re.1.max(im.1),
        };
        Fx { m: [crate::big::ldexp(re.0, re.1 - e), crate::big::ldexp(im.0, im.1 - e)], e }.norm()
    }
    fn pow2(m: Cx, e: i64) -> Fx {
        Fx { m, e }.norm()
    }
    fn is_zero(self) -> bool {
        self.m == [0., 0.]
    }
    #[inline]
    fn mul(self, o: Fx) -> Fx {
        Fx { m: cmul(self.m, o.m), e: self.e + o.e }.norm()
    }
    #[inline]
    fn add(self, o: Fx) -> Fx {
        if self.is_zero() {
            return o;
        }
        if o.is_zero() {
            return self;
        }
        let e = self.e.max(o.e);
        let (a, b) = (self.e - e, o.e - e);
        let s = |m: Cx, d: i64| if d < -1100 { [0., 0.] } else { cscale_pow2(m, d) };
        Fx { m: cadd(s(self.m, a), s(o.m, b)), e }.norm()
    }
    fn scale(self, k: f64) -> Fx {
        Fx { m: cscale(self.m, k), e: self.e }.norm()
    }
    /// log2 |x| (−∞ for zero).
    #[inline]
    fn log2(self) -> f64 {
        if self.is_zero() { f64::NEG_INFINITY } else { cabs(self.m).log2() + self.e as f64 }
    }
    fn to_c(self) -> Cx {
        cscale_pow2(self.m, self.e)
    }
}
/// log2 |x| of an extended-range value (for searches over reference orbits).
pub fn fx_log2(x: Fx) -> f64 {
    x.log2()
}
/// BLA table in extended range, for deep frames whose reference passes through values below
/// f64's range (deep minibrots). Radii are kept as log2.
pub struct BlaFx {
    z: Vec<Fx>,
    levels: Vec<Vec<(Fx, Fx, f64)>>,
}
impl BlaFx {
    pub fn build(zref: &[Cx], tiny: &[(usize, Fx)], c_max_log2: f64, cancel: &AtomicBool) -> Option<BlaFx> {
        let last = zref.len().saturating_sub(1);
        if last < 2 {
            return None;
        }
        let mut z: Vec<Fx> = zref.iter().map(|&c| Fx::from_c(c)).collect();
        for &(k, v) in tiny {
            if k < z.len() {
                z[k] = v;
            }
        }
        let eps = BLA_EPSILON.log2();
        let base: Vec<(Fx, Fx, f64)> = (1..last).map(|m| (z[m].scale(2.), Fx::from_c([1., 0.]), eps + z[m].log2())).collect();
        let mut levels = vec![base];
        while levels.last().unwrap().len() > 1 {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let next: Vec<(Fx, Fx, f64)> = levels
                .last()
                .unwrap()
                .chunks_exact(2)
                .map(|p| {
                    let ((ax, bx, rx), (ay, by, ry)) = (p[0], p[1]);
                    // r = min(rx, (ry − |Bx|·c_max)/|Ax|), in log2.
                    let bc = bx.log2() + c_max_log2;
                    let num = if ry > bc { ry + (1. - (bc - ry).exp2()).max(1e-300).log2() } else { f64::NEG_INFINITY };
                    (ay.mul(ax), ay.mul(bx).add(by), rx.min(num - ax.log2()))
                })
                .collect();
            levels.push(next);
            if levels.len() == 2 {
                levels[0] = Vec::new();
            }
        }
        Some(BlaFx { z, levels })
    }
    #[inline]
    fn lookup(&self, m: usize, dz_log2: f64, budget: usize) -> Option<(Fx, Fx, usize)> {
        if m == 0 {
            return None;
        }
        let k = m - 1;
        let top = (k.trailing_zeros() as usize).min(self.levels.len() - 1);
        let mut best = None;
        for l in 1..=top {
            let len = 1usize << l;
            match self.levels[l].get(k >> l) {
                Some(&(a, b, r)) if len <= budget && dz_log2 < r => best = Some((a, b, len)),
                _ => break,
            }
        }
        best
    }
}
/// One deep pixel entirely in extended range with an extended BLA table, handing over to the
/// f64 loop once δz is comfortably inside f64's range. δc = dcm·2^dce; the derivative is
/// tracked multiplied by the pixel size 2^pixel_exp (as `perturb_deep`).
#[allow(clippy::too_many_arguments)]
fn perturb_fx(dcm: Cx, dce: i64, pixel_exp: i64, t: &BlaFx, zref: &[Cx], limit: usize, track: bool, cancel: &AtomicBool, bla: Option<&Bla>) -> Option<(usize, f64, bool, [f64; 2], [f64; 2])> {
    let dc = Fx::pow2(dcm, dce);
    let unit = Fx::pow2([1., 0.], pixel_exp);
    let last = t.z.len() - 1;
    let (mut dz, mut der, mut m, mut n) = (FX0, FX0, 0usize, 0usize);
    let mut polls = 0u32;
    // Interior check as in `perturb_from`, in extended range: δz returning to its saved value
    // (relative 1e-10) at the same reference value, over an attracting stretch (log2 gain < 0).
    let periodic = PERIODIC.with(|p| p.get());
    let (mut saved, mut saved_z, mut next_save, mut gain, mut saved_n) = (FX0, Fx { m: [f64::NAN; 2], e: 0 }, 16usize, 0f64, 0usize);
    while n < limit {
        polls += 1;
        if polls % 64 == 0 && cancel.load(Ordering::Relaxed) {
            return None;
        }
        if let Some((a, b, len)) = if no_fx_bla() { None } else { t.lookup(m, dz.log2(), limit - n) } {
            dz = a.mul(dz).add(b.mul(dc));
            if track {
                der = a.mul(der).add(b.mul(unit));
            }
            gain += 2. * a.log2();
            m += len;
            n += len;
            continue;
        }
        let zm = t.z[m];
        let z = zm.add(dz);
        let zl = z.log2();
        if periodic {
            if zm == saved_z && gain < 0. && dz.add(saved.scale(-1.)).log2() < dz.log2() - 33.2 {
                let zc = z.to_c();
                return Some((limit, -((n - saved_n) as f64), false, zc, der.to_c()));
            }
            gain = (gain + 2. + 2. * zl).min(1e6);
            if n >= next_save {
                saved = dz;
                saved_n = n;
                saved_z = zm;
                next_save = n * 2;
                gain = 0.;
            }
        }
        if zl > 1. {
            return Some((n, z.to_c()[0].powi(2) + z.to_c()[1].powi(2), true, z.to_c(), der.to_c()));
        }
        // Hand over to f64 only where the reference is tiny (near the nucleus) and this pixel's
        // orbit is comfortably inside f64's range there: between those points δz can look
        // large, yet the orbit returns near the nucleus every period, and the next step there
        // is δz′ ≈ δz², which must not underflow either (hence 2^-450, not 2^-900).
        if zm.log2() < TINY_LOG2 && dz.log2() > -450. && zl > -450. {
            return perturb_from(dc.to_c(), zref, limit, track, cancel, dz.to_c(), der.to_c(), n, m, unit.to_c()[0], bla);
        }
        if zl < dz.log2() || m == last {
            dz = z;
            m = 0;
        }
        if track {
            der = z.scale(2.).mul(der).add(unit);
        }
        dz = t.z[m].scale(2.).add(dz).mul(dz).add(dc);
        m += 1;
        n += 1;
    }
    let z = t.z[m.min(last)].add(dz).to_c();
    let r = z[0] * z[0] + z[1] * z[1];
    Some((limit, r, r > 4., z, der.to_c()))
}
/// Cubic series δzₙ ≈ Aₙδc + Bₙδc² + Cₙδc³ around the reference orbit, valid for every pixel
/// of the frame up to iteration `skip`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Series {
    pub skip: usize,
    a: Cx,
    b: Cx,
    c: Cx,
}
impl Series {
    fn eval(&self, dc: Cx) -> (Cx, Cx) {
        let dc2 = cmul(dc, dc);
        let dz = cadd(cadd(cmul(self.a, dc), cmul(self.b, dc2)), cmul(self.c, cmul(dc2, dc)));
        // d(δz)/dδc = A + 2Bδc + 3Cδc² equals dz/dc of the full orbit.
        let der = cadd(cadd(self.a, cscale(cmul(self.b, dc), 2.)), cscale(cmul(self.c, dc2), 3.));
        (dz, der)
    }
}
/// Plain perturbation (no rebasing) for `steps` iterations, used to validate a series skip.
fn exact_delta(dc: Cx, zref: &[Cx], steps: usize) -> Option<Cx> {
    let mut dz = [0., 0.];
    for n in 0..steps {
        let z = cadd(zref[n], dz);
        if z[0] * z[0] + z[1] * z[1] > 4. {
            return None;
        }
        dz = cadd(cmul(cadd(cscale(zref[n], 2.), dz), dz), dc);
    }
    Some(dz)
}
/// Find how many iterations can be skipped for a frame whose pixel offsets satisfy
/// |δc| ≤ `radius`, then confirm at probe points (corners and centre of `probes`).
pub fn series_for(zref: &[Cx], radius: f64, limit: usize, probes: &[Cx], cancel: &AtomicBool) -> Series {
    let max = limit.min(zref.len().saturating_sub(2));
    let mut history = Vec::with_capacity(max.min(1 << 20) + 1);
    let (mut a, mut b, mut c) = ([0f64; 2], [0f64; 2], [0f64; 2]);
    history.push(Series::default());
    for n in 0..max {
        if n % 4096 == 0 && cancel.load(Ordering::Relaxed) {
            break;
        }
        let z2 = cscale(zref[n], 2.);
        let na = cadd(cmul(z2, a), [1., 0.]);
        let nb = cadd(cmul(z2, b), cmul(a, a));
        let nc = cadd(cmul(z2, c), cscale(cmul(a, b), 2.));
        // Stop when the cubic term is no longer negligible against the linear one, or values
        // leave the comfortable f64 range.
        let (ta, tc) = (cabs(na) * radius, cabs(nc) * radius.powi(3));
        if !(ta.is_finite() && tc.is_finite()) || cabs(na) > 1e250 || tc > 1e-9 * ta || (cabs(cadd(zref[n + 1], [0., 0.])) > 2.) {
            break;
        }
        a = na;
        b = nb;
        c = nc;
        history.push(Series { skip: n + 1, a, b, c });
    }
    // Validate against exact perturbation; halve the skip until every probe agrees.
    let mut k = history.len() - 1;
    while k > 0 {
        let s = history[k];
        let ok = probes.iter().all(|&dc| match exact_delta(dc, zref, s.skip) {
            Some(exact) => {
                let (approx, _) = s.eval(dc);
                cabs(cadd(approx, cscale(exact, -1.))) <= 1e-6 * cabs(exact).max(1e-300) + 1e-300
            }
            None => false,
        });
        if ok {
            return s;
        }
        k /= 2;
    }
    Series::default()
}
fn perturb(dc: [f64; 2], zref: &[[f64; 2]], limit: usize, track: bool, cancel: &AtomicBool, series: Option<&Series>) -> Option<(usize, f64, bool, [f64; 2], [f64; 2])> {
    let (mut dz, mut der, mut start) = ([0f64; 2], [0f64; 2], 0);
    if let Some(s) = series.filter(|s| s.skip > 0) {
        (dz, der) = s.eval(dc);
        start = s.skip;
    }
    perturb_from(dc, zref, limit, track, cancel, dz, der, start, start, 1., None)
}
/// One linear step of the bilinear approximation: δz ↦ A·δz + B·δc over `len` iterations,
/// valid while |δz| < r.
#[derive(Clone, Copy, Debug)]
struct BlaStep {
    a: Cx,
    b: Cx,
    r: f64,
}
/// Bilinear approximation table (Zhuoran; as in Fraktaler/Imagina). Level l, entry j covers
/// reference iterations 1 + j·2^l … 1 + (j+1)·2^l. While |δz| is small next to |Zₘ| the
/// perturbation step δz′ = 2Zₘδz + δz² + δc is linear, and consecutive linear steps compose,
/// so a pixel can jump 2^l iterations at once. Radii include the δc term for the frame's
/// largest |δc|, so one table serves every pixel.
pub struct Bla {
    levels: Vec<Vec<BlaStep>>,
    quadratic: Option<quadratic::Quadratic>,
}
/// Relative size of the dropped δz² term per step. Smaller = more exact, fewer skips.
pub const BLA_EPSILON: f64 = 1.0 / (1u64 << 53) as f64;
impl Bla {
    pub fn build(zref: &[Cx], c_max: f64, cancel: &AtomicBool) -> Option<Bla> {
        let last = zref.len().saturating_sub(1);
        if last < 2 {
            return None;
        }
        let base: Vec<BlaStep> = (1..last)
            .map(|m| {
                let z = zref[m];
                BlaStep { a: cscale(z, 2.), b: [1., 0.], r: BLA_EPSILON * cabs(z) }
            })
            .collect();
        Self::from_steps(base, c_max, cancel)
    }
    /// Build the merged levels from single steps (entry k covers reference step k+1 → k+2).
    fn from_steps(base: Vec<BlaStep>, c_max: f64, cancel: &AtomicBool) -> Option<Bla> {
        if base.len() < 2 {
            return None;
        }
        let mut levels = vec![base];
        while levels.last().unwrap().len() > 1 {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let prev = levels.last().unwrap();
            let next: Vec<BlaStep> = prev
                .chunks_exact(2)
                .map(|p| {
                    let (x, y) = (p[0], p[1]);
                    let ax = cabs(x.a);
                    let ry = ((y.r - cabs(x.b) * c_max) / ax.max(1e-300)).max(0.);
                    BlaStep { a: cmul(y.a, x.a), b: cadd(cmul(y.a, x.b), y.b), r: x.r.min(ry) }
                })
                .collect();
            levels.push(next);
            // Single steps run through the ordinary loop, so level 0 is never looked up:
            // free it once level 1 exists (halves the table's memory).
            if levels.len() == 2 {
                levels[0] = Vec::new();
            }
        }
        Some(Bla { levels, quadratic: None })
    }
    /// The longest valid step at reference index m for |δz|² = dz2 within `budget` iterations.
    #[inline]
    fn lookup(&self, m: usize, dz2: f64, budget: usize) -> Option<(&BlaStep, usize)> {
        if m == 0 {
            return None;
        }
        let k = m - 1;
        let top = (k.trailing_zeros() as usize).min(self.levels.len() - 1);
        // Radii never grow with the level (a merge takes the min), so climb from the shortest
        // step and stop at the first one that fails: most rejected lookups cost one compare.
        let mut best = None;
        for l in 1..=top {
            let len = 1usize << l;
            match self.levels[l].get(k >> l) {
                Some(s) if len <= budget && dz2 < s.r * s.r => best = Some((s, len)),
                _ => break,
            }
        }
        best
    }
}
/// Perturbation loop from iteration `start` (reference index = `start`) with state δz and
/// derivative `der`; `unit` is the derivative's additive term (1 for dz/dc, or the pixel size
/// when tracking dz/dc × pixel for extended-range renders). With a BLA table, valid stretches
/// of the reference are applied as single linear steps.
#[allow(clippy::too_many_arguments)]
#[inline]
fn perturb_from(dc: Cx, zref: &[Cx], limit: usize, track: bool, cancel: &AtomicBool, dz: Cx, der: Cx, start: usize, m0: usize, unit: f64, bla: Option<&Bla>) -> Option<(usize, f64, bool, [f64; 2], [f64; 2])> {
    perturb_from_impl::<false>(dc,zref,limit,track,cancel,dz,der,start,m0,unit,bla)
}
#[allow(clippy::too_many_arguments)]
fn perturb_from_impl<const PROFILE: bool>(dc: Cx, zref: &[Cx], limit: usize, track: bool, cancel: &AtomicBool, mut dz: Cx, mut der: Cx, start: usize, m0: usize, unit: f64, bla: Option<&Bla>) -> Option<(usize, f64, bool, [f64; 2], [f64; 2])> {
    let last = zref.len() - 1;
    let mut m = m0.min(last);
    let mut n = start;
    let mut polls = 0u32;
    // After a rejected lookup |δz| usually keeps growing until the next rebase, so stop asking
    // until then (speed only: every applied step is still validated by its radius).
    let mut armed = bla.is_some();
    // Brent-style periodicity check: compare with z saved at power-of-two iterations.
    let periodic = PERIODIC.with(|p| p.get());
    // `gain` = |Π 2z|² since the save: only an attracting cycle (gain < 1) means interior;
    // near Misiurewicz points escaping orbits shadow repelling cycles very closely.
    let (mut saved, mut saved_m, mut next_save, mut gain) = ([f64::NAN; 2], usize::MAX, 16usize.max(start + 1), 1f64);
    // Reference value at the save: a periodic reference (minibrot nucleus) repeats its values
    // bit for bit, so the same phase can be recognised even when m keeps increasing.
    let mut saved_z = [f64::NAN; 2];
    let mut saved_n = 0usize;
    while n < limit {
        #[cfg(test)]
        if PROFILE { normal_form_research::count(0, 1); }
        polls += 1;
        if polls % 64 == 0 && cancel.load(Ordering::Relaxed) {
            return None;
        }
        if armed {
            let linear = bla.unwrap().lookup(m,dz[0]*dz[0]+dz[1]*dz[1],limit-n);
            // A quadratic evaluation costs more than a linear one. Prefer it only
            // when it buys a substantially longer jump, never a shorter shortcut.
            let quadratic = bla.unwrap().quadratic.as_ref().and_then(|q| q.lookup(m,dz[0]*dz[0]+dz[1]*dz[1],limit-n))
                .filter(|(_,len)| *len > linear.map_or(4,|(_,n)|n*4));
            let shortcut = if let Some((s, len)) = quadratic {
                let (pw, pc) = if track || periodic { s.jacobians(dz, dc) } else { ([0.;2],[0.;2]) };
                Some((s.apply(dz, dc), if track { cadd(cmul(pw, der), cscale(pc, unit)) } else { der }, pw, len))
            } else {
                linear.map(|(s,len)|
                    (cadd(cmul(s.a,dz),cmul(s.b,dc)), if track {cadd(cmul(s.a,der),cscale(s.b,unit))} else {der}, s.a, len))
            };
            match shortcut {
                Some((next, derivative, jacobian, len)) => {
                    #[cfg(test)]
                    if PROFILE { normal_form_research::count(1, len); }
                    dz = next;
                    der = derivative;
                    m += len;
                    n += len;
                    // A jump's linear factor A is the product of 2Z over the skipped steps,
                    // i.e. the cycle gain across it (δz is small next to Z by validity).
                    gain = (gain * (jacobian[0]*jacobian[0]+jacobian[1]*jacobian[1])).min(1e200);
                    // The interior test also runs after jumps: otherwise a pixel whose returns
                    // are all inside BLA steps is never recognised (it runs to the cap).
                    if periodic && m <= last && (m == saved_m || zref[m] == saved_z) {
                        let sc = dz[0].abs().max(dz[1].abs());
                        let same = sc > 0. && {
                            let (ex, ey) = ((dz[0] - saved[0]) / sc, (dz[1] - saved[1]) / sc);
                            ex * ex + ey * ey <= INTERIOR_TOLERANCE * ((dz[0] / sc).powi(2) + (dz[1] / sc).powi(2))
                        };
                        if same && gain < 1. {
                            let zr = zref[m];
                            return Some((limit, -((n - saved_n) as f64), false, [zr[0] + dz[0], zr[1] + dz[1]], der));
                        }
                    }
                    if periodic && n >= next_save {
                        saved = dz;
                        saved_m = m;
                        saved_n = n;
                        saved_z = zref[m.min(last)];
                        next_save = n * 2;
                        gain = 1.;
                    }
                    continue;
                }
                // Only a real rejection (an aligned index with level-1 steps) disarms.
                None if m > 0 && (m - 1) % 2 == 0 => armed = false,
                None => {}
            }
        }
        let zr = zref[m];
        let z = [zr[0] + dz[0], zr[1] + dz[1]];
        let r = z[0] * z[0] + z[1] * z[1];
        if r > 4. {
            return Some((n, r, true, z, der));
        }
        if periodic {
            // Scale-free test on the pixel's own deviation δz at the same reference phase: an
            // interior pixel's δz settles into the cycle, an escaping one keeps growing.
            // Normalised by |δz| first: at deep zooms δz² underflows to 0, which would make
            // any small change pass the test (false interiors below ~1e-160).
            let s = dz[0].abs().max(dz[1].abs());
            let same = s > 0. && {
                let (ex, ey) = ((dz[0] - saved[0]) / s, (dz[1] - saved[1]) / s);
                ex * ex + ey * ey <= INTERIOR_TOLERANCE * ((dz[0] / s).powi(2) + (dz[1] / s).powi(2))
            };
            if (m == saved_m || zref[m] == saved_z) && same && gain < 1. {
                return Some((limit, -((n - saved_n) as f64), false, z, der));
            }
            gain = (gain * 4. * r).min(1e200);
            if n >= next_save {
                saved = dz;
                saved_m = m;
                saved_n = n;
                saved_z = zref[m];
                next_save = n * 2;
                gain = 1.;
            }
        }
        if r < dz[0] * dz[0] + dz[1] * dz[1] || m == last {
            #[cfg(test)]
            if PROFILE { normal_form_research::count(2, 1); }
            dz = z;
            m = 0;
            armed = bla.is_some();
        }
        if track {
            der = [2. * (z[0] * der[0] - z[1] * der[1]) + unit, 2. * (z[0] * der[1] + z[1] * der[0])];
        }
        let zr = zref[m];
        let a = [2. * zr[0] + dz[0], 2. * zr[1] + dz[1]];
        dz = [a[0] * dz[0] - a[1] * dz[1] + dc[0], a[0] * dz[1] + a[1] * dz[0] + dc[1]];
        m += 1;
        n += 1;
    }
    let zr = zref[m.min(last)];
    let z = [zr[0] + dz[0], zr[1] + dz[1]];
    let r = z[0] * z[0] + z[1] * z[1];
    Some((limit, r, r > 4., z, der))
}
/// Extended-range linear skip for spans below f64's range: while every pixel's δz is far
/// below 2^-900, δzₙ = Aₙ·δc exactly up to a relative error of |δz| (the δz² term), with
/// Aₙ₊₁ = 2ZₙAₙ + 1 shared by the whole frame. Aₙ is kept as mantissa × 2^exp.
#[derive(Clone, Copy, Debug)]
pub struct DeepSkip {
    pub skip: usize,
    a: Cx,
    exp: i64,
}
/// Advance A until |A|·radius reaches 2^-900 (radius = 2^radius_exp, the frame half-diagonal).
pub fn deep_skip(zref: &[Cx], limit: usize, radius_exp: f64, cancel: &AtomicBool) -> Result<DeepSkip, String> {
    let (mut a, mut e) = ([0f64; 2], 0i64);
    let max = limit.min(zref.len().saturating_sub(2));
    for n in 0..max {
        if n % 65536 == 0 && cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let size = if a == [0., 0.] { f64::NEG_INFINITY } else { cabs(a).log2() + e as f64 };
        if size + radius_exp > -900. {
            return Ok(DeepSkip { skip: n, a, exp: e });
        }
        let one = crate::big::ldexp(1., -e);
        a = cadd(cmul(cscale(zref[n], 2.), a), [one, 0.]);
        let m = cabs(a);
        if m > 1e100 || (m < 1e-100 && m > 0.) {
            let k = m.log2().floor() as i64;
            a = cscale(a, crate::big::ldexp(1., -k));
            e += k;
        }
    }
    Ok(DeepSkip { skip: max, a, exp: e })
}
/// One extended-range pixel: δc = dcm·2^dce. Returns `perturb`'s tuple, with the derivative
/// already multiplied by the pixel size (pass pixel = 1 to `surface`).
#[allow(clippy::too_many_arguments)]
fn perturb_deep(dcm: Cx, dce: i64, pixel_exp: i64, skip: &DeepSkip, zref: &[Cx], limit: usize, track: bool, cancel: &AtomicBool, bla: Option<&Bla>) -> Option<(usize, f64, bool, [f64; 2], [f64; 2])> {
    let am = cmul(skip.a, dcm);
    let dz = cscale_pow2(am, skip.exp + dce);
    let der = cscale_pow2(skip.a, skip.exp + pixel_exp);
    let dc = cscale_pow2(dcm, dce);
    perturb_from(dc, zref, limit, track, cancel, dz, der, skip.skip, skip.skip, crate::big::ldexp(1., pixel_exp), bla)
}
fn stable_colour(n: usize, mut r: f64, mut z: [f64; 2], c: [f64; 2]) -> (usize, f64) {
    let mut count = n;
    for _ in 0..3 {
        let next = [z[0] * z[0] - z[1] * z[1] + c[0], 2. * z[0] * z[1] + c[1]];
        let next_r = next[0] * next[0] + next[1] * next[1];
        if !next_r.is_finite() {
            break;
        }
        z = next;
        r = next_r;
        count += 1;
    }
    (count, r)
}
fn linear(c: u8) -> f64 {
    static LUT: std::sync::OnceLock<[f64; 256]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            let x = i as f64 / 255.;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        })
    })[c as usize]
}
fn srgb(x: f64) -> u8 {
    let x = x.clamp(0., 1.);
    let x = if x <= 0.0031308 {
        x * 12.92
    } else {
        1.055 * x.powf(1. / 2.4) - 0.055
    };
    (x * 255.).round() as u8
}
#[cfg(test)]
#[path = "detail_accel_tests.rs"]
mod acceleration_tests;

pub fn render(
    request: Request,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
) -> Result<Frame, String> {
    render_inner(request, cancel, progress, None)
}
pub fn render_reusing(request: Request, cancel: &AtomicBool, progress: &AtomicUsize, cache: &mut ReferenceCache) -> Result<Frame, String> {
    render_inner(request, cancel, progress, Some(cache))
}
fn render_inner(request: Request, cancel: &AtomicBool, progress: &AtomicUsize, mut cache: Option<&mut ReferenceCache>) -> Result<Frame, String> {
    request.config.validate()?;
    let [w, h] = request.size;
    if w < 1
        || h < 1
        || w > 4096
        || h > 4096
        || w * h > 9_000_000
        || !(1..=MAX_SAMPLES).contains(&request.samples)
    {
        return Err("Render size/sample budget exceeded".into());
    }
    let started = std::time::Instant::now();
    if let Some(source) = request.sieve { return crate::sieves::render(request,source,cancel,progress); }
    // Image-only sources render at the supersampled size and box-filter down.
    let s = request.samples;
    let image = if let Some(scene) = &request.config.raymarch {
        Some(crate::raymarch::render(scene, [w * s, h * s], cancel, progress)?)
    } else if let Some(sys) = &request.config.lyapunov {
        let center = [Dd::parse(&request.config.center[0])?.value(), Dd::parse(&request.config.center[1])?.value()];
        Some(crate::lyapunov::render(sys, center, request.config.span, [w * s, h * s], cancel, progress)?)
    } else if let Some(b) = &request.config.buddhabrot {
        let center = [Dd::parse(&request.config.center[0])?.value(), Dd::parse(&request.config.center[1])?.value()];
        Some(crate::buddhabrot::render(b, center, request.config.span, [w * s, h * s], cancel, progress)?)
    } else if let Some(system) = &request.config.ifs {
        let (img, key, gpu_used) = crate::ifs::render_deep_keyed_device(system, &request.config.center, request.config.log10_span(), [w * s, h * s], request.config.gpu, cancel, progress)?;
        // Key at output size: mean over each s×s block of non-empty samples.
        let small: Vec<f32> = (0..w * h).map(|k| {
            let (x, y) = (k % w, k / w);
            let (mut sum, mut n) = (0f32, 0f32);
            for sy in 0..s { for sx in 0..s {
                let v = key[(y * s + sy) * w * s + x * s + sx];
                if v >= 0. { sum += v; n += 1.; }
            } }
            if n > 0. { sum / n } else { -1. }
        }).collect();
        return Ok(Frame { ifs_backend: Some(if gpu_used { "IFS GPU" } else if request.config.gpu { "IFS CPU (GPU fallback)" } else { "IFS CPU" }), skipped: 0, image: downsample(&img, [w, h], s), field: None, key: Some(std::sync::Arc::new(small)), request, unresolved: 0, escaped_iterations: None, elapsed: started.elapsed().as_secs_f64() });
    } else {
        None
    };
    if let Some(big) = image {
        return Ok(Frame { ifs_backend: None, skipped: 0, image: downsample(&big, [w, h], s), field: None, key: None, request, unresolved: 0, escaped_iterations: None, elapsed: started.elapsed().as_secs_f64() });
    }
    let precision = request.precision();
    let formula = match request.config.formula.trim() {
        "" => None,
        f => Some(crate::formula::Program::parse(f)?),
    };
    // Custom formulas: f64 down to ~1e-13; below that, perturbation around an arbitrary-
    // precision reference (Mandelbrot-style planes, escape mode) to ~1e-290, otherwise
    // double-double (arithmetic/abs/conj formulas) to ~1e-28.
    // True span as f64 (formulas use f64 offsets, valid to ~1e-300 even when the depth is
    // stored as span × 10^-decades).
    let true_span = 10f64.powf(request.config.log10_span());
    let formula_pert = formula.as_ref().is_some_and(|f| {
        true_span / (w as f64) < 2e-15 && f.perturb_capable() && request.config.formula_perturbation
    });
    let formula_dd = !formula_pert && formula.as_ref().is_some_and(|f| request.config.span / (w as f64) < 2e-15 && f.dd_capable());
    let formula_ref = match (&formula, formula_pert) {
        (Some(f), true) => Some(formula_reference(f, &request.config, request.julia, cancel)?),
        _ => None,
    };
    let formula_ref = formula_ref.as_deref();
    // BLA for holomorphic single-stage formulas in escape mode.
    let fbla_table = match (&formula, formula_ref) {
        (Some(f), Some(zr)) if request.config.bla && f.holomorphic() && f.stage_count() == 1 && !request.config.formula_converge => {
            let k = request.julia.unwrap_or(request.config.formula_z0);
            let cref = if pixel_is_c(&request.config, request.julia) { num_complex::Complex64::new(Dd::parse(&request.config.center[0])?.value(), Dd::parse(&request.config.center[1])?.value()) } else { num_complex::Complex64::new(k[0], k[1]) };
            let c_max = if pixel_is_c(&request.config, request.julia) { 0.5 * true_span * (1f64).hypot(h as f64 / w as f64) } else { 0. };
            formula_bla(f, zr, cref, c_max, cancel)
        }
        _ => None,
    };
    let fbla = fbla_table.as_ref();
    // Extended range for formulas: frame-wide linear skip, then f64 per pixel.
    let fskip = match (&formula, formula_ref) {
        (Some(f), Some(zr)) if request.config.log10_span() < -295. => {
            let plane_c = pixel_is_c(&request.config, request.julia);
            let k = request.julia.unwrap_or(request.config.formula_z0);
            let cref = if plane_c { num_complex::Complex64::new(Dd::parse(&request.config.center[0])?.value(), Dd::parse(&request.config.center[1])?.value()) } else { num_complex::Complex64::new(k[0], k[1]) };
            let radius = request.config.log10_span() * std::f64::consts::LOG2_10 + (0.5 * (1f64).hypot(h as f64 / w as f64)).log2();
            let (n0, p) = formula_deep_skip(f, zr, cref, plane_c, radius, cancel)?;
            // When the skip stopped below f64's range (abs at a zero component), pixels
            // continue in extended range (`formula_perturb_fx`) before f64.
            let extended = p.log2() + radius < -980. && n0 + 1 < zr.len();
            Some(((n0, p), cref, plane_c, extended))
        }
        _ => None,
    };
    if let Some(f) = &formula {
        let pixel = true_span / w as f64;
        let pert_ok = f.perturb_capable() && request.config.formula_perturbation;
        // Below ~1e-300 typed formulas use the extended-range Jacobian skip.
        let ext_ok = pert_ok;
        if (pixel < 2e-15 && !f.dd_capable() && !pert_ok) || (pixel < 1e-30 && !(pert_ok && (pixel > 1e-300 || ext_ok))) {
            return Err(if f.dd_capable() {
                "Custom formulas zoom to about span 1e-290 by perturbation (1e-28 with Deep zoom off); clear the formula for deeper z² + c".into()
            } else {
                "This formula uses sin/cos/exp/log/sqrt or a non-integer power, which run in f64 and stop near span 1e-13; arithmetic-only formulas go to about 1e-28".into()
            });
        }
    }
    if precision == Precision::Binary64 && formula.is_none() && request.config.span / (w as f64) < 2e-15 {
        return Err("Binary64 cannot resolve these pixels; select Auto or DoubleDouble".into());
    }
    let center = [
        Dd::parse(&request.config.center[0])?,
        Dd::parse(&request.config.center[1])?,
    ];
    if request
        .julia
        .is_some_and(|c| !c.iter().all(|x| x.is_finite() && x.abs() <= 1e6))
    {
        return Err("Julia parameter outside the detail renderer's supported range".into());
    }
    let magnitude = center.iter().map(|x| x.value().abs()).fold(1., f64::max);
    let pixel = request.config.span / w as f64;
    if (precision == Precision::Binary64 && formula.is_none() && pixel < magnitude * 2e-15)
        || (precision == Precision::DoubleDouble && pixel < magnitude * 1e-29)
    {
        return Err(if request.julia.is_some() {
            "Pixel spacing is below double-double precision; Julia deep zoom stops near 1e-26".into()
        } else {
            "Pixel spacing is below the selected precision; choose Auto or Perturbation".into()
        });
    }
    let log10 = request.config.log10_span();
    let deep = log10 < DEEP_LOG10;
    if deep && request.julia.is_some() {
        return Err("Extended-range zoom is available for the Mandelbrot set only".into());
    }
    if pixel < 1e-300 && !deep {
        return Err("Pixel spacing below 1e-300 cannot be represented".into());
    }
    let use_gpu = request.config.gpu
        && !request.config.layers.iter().any(|l| l.enabled && matches!(l.source,LayerSource::Stripe|LayerSource::Period))
        && request.exp_band.is_none()
        && request.config.trap.is_none()
        && formula.is_none()
        && request.julia.is_none()
        && request.sphere.is_none()
        && !deep
        && request.config.span >= crate::gpu::MIN_SPAN
        && request.config.iterations <= crate::gpu::MAX_ITERATIONS;
    let (zref, tiny) = if precision == Precision::Perturbation || use_gpu {
        let (z, tiny) = match cache.as_deref_mut() {
            Some(cache) => cache.reference(&request.config, cancel)?,
            None => {
                let (z, t) = reference_orbit_ext(&request.config.center, log10, request.config.iterations, cancel)?;
                (Arc::new(z), Arc::new(t))
            }
        };
        (Some(z), tiny)
    } else {
        (None, Arc::new(vec![]))
    };
    if use_gpu {
        if let Some(frame) = render_gpu(&request, zref.as_deref().unwrap(), started, cancel, progress, cache.as_deref_mut())? {
            return Ok(frame);
        }
    }
    // Custom formulas on the GPU (compiled to WGSL), while f32 resolves the pixels.
    if let Some(f) = &formula {
        let cfg = &request.config;
        let mag = center.iter().map(|x| x.value().abs()).fold(1., f64::max);
        let gpu_ok = cfg.gpu && !cfg.deep() && request.sphere.is_none() && request.exp_band.is_none() && cfg.trap.is_none() && cfg.relief <= 0. && cfg.edges <= 0.
            && !cfg.layers.iter().any(|l| l.enabled && matches!(l.source, LayerSource::Stripe | LayerSource::Distance | LayerSource::Slope))
            && cfg.span / w as f64 > 2e-6 * mag;
        if gpu_ok {
            if let Some(frame) = render_gpu_formula(&request, f, [center[0].value(), center[1].value()], started, cancel, progress)? {
                return Ok(frame);
            }
        }
    }
    let zref = zref.as_ref().map(|z| &z[..z.len().min(request.config.iterations+1)]);
    // Extended range: δc = (fraction of the span) × f·2^e, with the span = f·2^e, f ∈ [1, 2).
    let l2 = log10 * std::f64::consts::LOG2_10;
    let (span_e, span_f) = (l2.floor() as i64, 2f64.powf(l2 - l2.floor()));
    let pixel_fraction = if request.sphere.is_some() {
        let a=request.offset(w as f64/2.,h as f64/2.);
        let b=request.offset(w as f64/2.+1.,h as f64/2.);
        ((b[0]-a[0]+0.5).rem_euclid(1.)-0.5).hypot(b[1]-a[1]).max(1e-12)
    } else {1./w as f64};
    let pixel_exp = (l2 + pixel_fraction.log2()).round() as i64;
    let skip = match zref {
        Some(zr) if deep => Some(deep_skip(zr, request.config.iterations, l2 + (if request.exp_band.is_some() {1.0} else if request.sphere.is_some() {0.56} else {0.5 * (1f64).hypot(h as f64 / w as f64)}).log2(), cancel)?),
        _ => None,
    };
    let skip = skip.as_ref();
    // A reference passing through values below f64's range (deep minibrots) needs the
    // extended-range loop: the shared linear skip would be invalid near those iterations.
    let fx_table = match zref {
        Some(zr) if deep && (!tiny.is_empty() || force_fx()) => {
            let c_max_log2 = l2 + if request.exp_band.is_some() { 0. } else { (0.5 * (1f64).hypot(h as f64 / w as f64)).log2() };
            Some(BlaFx::build(zr, &tiny, c_max_log2, cancel).ok_or("Cancelled")?)
        }
        _ => None,
    };
    let fx_table = fx_table.as_ref();
    let bla_table = match zref {
        Some(zr) if request.config.bla && request.julia.is_none() && request.sphere.is_none() => {
            // Largest |δc| in the frame (zero below f64's range, where it is negligible).
            let c_max = if deep { 0. } else if request.exp_band.is_some() { request.config.span } else { 0.5 * request.config.span * (1f64).hypot(h as f64 / w as f64) };
            let q = request.config.quadratic_skipping && !deep;
            if let Some(cache) = cache.as_deref_mut() {
                cache.table(zr,c_max,q,cancel)
            } else {
                let mut table = Bla::build(zr,c_max,cancel);
                if q { if let Some(t) = &mut table { t.quadratic = quadratic::Quadratic::build(zr,c_max,1e-18,cancel); } }
                table.map(Arc::new)
            }
        }
        _ => None,
    };
    let bla = bla_table.as_deref();
    let series = match zref {
        Some(_) if deep || bla.is_some() => None,
        Some(zr) if request.config.series_approximation && request.sphere.is_none() => {
            let hx = request.config.span / 2.;
            let hy = hx * h as f64 / w as f64;
            let probes = [[-hx, -hy], [hx, -hy], [-hx, hy], [hx, hy], [0., 0.], [hx * 0.5, -hy * 0.3]];
            Some(series_for(zr, hx.hypot(hy), request.config.iterations, &probes, cancel))
        }
        _ => None,
    };
    let series = series.as_ref();
    let mut pixels = vec![Color32::BLACK; w * h];
    let unresolved = AtomicUsize::new(0);
    let min_escaped = AtomicUsize::new(usize::MAX);
    let max_escaped = AtomicUsize::new(0);
    let available = std::thread::available_parallelism()
        .map(|x| x.get())
        .unwrap_or(1);
    let threads = if request.config.workers == 0 {
        available
    } else {
        request.config.workers.min(available)
    }
    .clamp(1, h);
    let cfg = &request.config;
    let track = needs_derivatives(cfg);
    let adaptive = cfg.adaptive_aa;
    let want_stripe = cfg.layers.iter().any(|l| l.enabled && l.source == LayerSource::Stripe);
    let pixel_size = cfg.span * pixel_fraction;
    // Rows are handed out dynamically so expensive regions (deep interiors, filaments) do not
    // leave other threads idle.
    let next_row = AtomicUsize::new(0);
    let finished: std::sync::Mutex<Vec<(usize, Vec<Color32>, Vec<Sample>)>> = std::sync::Mutex::new(Vec::with_capacity(h));
    let keep = w * h * request.samples * request.samples <= MAX_FIELD_SAMPLES;
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let mapping = &request;
            let (unresolved, next_row, finished) = (&unresolved, &next_row, &finished);
            let (min_escaped, max_escaped) = (&min_escaped, &max_escaped);
            let formula = formula.as_ref();
            let periodic = cfg.periodicity;
            let tol = (pixel_size * 1e-3).powi(2).min(PERIOD_EPS);
            scope.spawn(move || {
                PERIODIC.with(|p| p.set(periodic));
                PERIOD_TOL.with(|p| p.set(tol));
                let mut stack = formula.map(|f| f.stack()).unwrap_or_default();
                let mut dual: Vec<crate::formula::Dual> = Vec::with_capacity(16);
                let mut ddstack: Vec<crate::formula::Cd> = Vec::with_capacity(16);
                let mut pstack: Vec<(num_complex::Complex64, num_complex::Complex64)> = Vec::with_capacity(16);
                let mut fxstack: Vec<(num_complex::Complex64, Fx)> = Vec::with_capacity(16);
                let mut local = Vec::new();
                let (mut local_min, mut local_max) = (usize::MAX, 0);
                loop {
                    let py = next_row.fetch_add(1, Ordering::Relaxed);
                    if py >= h || cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let mut row = vec![Color32::BLACK; w];
                    let mut fields = Vec::with_capacity(if keep { w * request.samples * request.samples } else { 0 });
                    let mut cell = Vec::with_capacity(request.samples * request.samples);
                    for (px, pixel) in row.iter_mut().enumerate() {
                        // Adaptive antialiasing: compute the grid's four corners first and only
                        // fill in the rest where they disagree (flat areas cost 4 samples).
                        let s = request.samples;
                        let probe = adaptive && s >= 3;
                        let corners = [(0, 0), (s - 1, 0), (0, s - 1), (s - 1, s - 1)];
                        let mut order: Vec<(usize, usize)> = if probe { corners.to_vec() } else { (0..s * s).map(|k| (k % s, k / s)).collect() };
                        let mut slots: Vec<Option<Sample>> = vec![None; s * s];
                        let mut next = 0;
                        while next < order.len() {
                            let (sx, sy) = order[next];
                            next += 1;
                            {
                                let offset=mapping.offset(px as f64+(sx as f64+0.5)/request.samples as f64,py as f64+(sy as f64+0.5)/request.samples as f64);
                                let (fx,fy)=(offset[0]*cfg.span,offset[1]*cfg.span);
                                let (x,y)=(center[0]+Dd::from(fx),center[1]+Dd::from(fy));
                                // Colour value set directly by convergent formulas (root basins).
                                let mut basin: Option<f64> = None;
                                let result = if let Some(f) = formula {
                                    let p = num_complex::Complex64::new(x.value(), y.value());
                                    let k = num_complex::Complex64::new(cfg.formula_z0[0], cfg.formula_z0[1]);
                                    let (z0, c) = match request.julia {
                                        Some(j) => (p, num_complex::Complex64::new(j[0], j[1])),
                                        // Newton-style planes: the pixel is the starting z; z₀ is the c constant.
                                        None if cfg.formula_pixel_z => (p, k),
                                        None => (k, p),
                                    };
                                    let eps = if cfg.formula_converge { 1e-12 } else { 0. };
                                    // With relief/edges, track the derivative by forward-mode differentiation.
                                    let (n, r, state, z, fder) = if let Some(zr) = formula_ref {
                                        let (n, r, s, z) = match &fskip {
                                            // δ = P·(pixel offset as m·2^e); δc itself underflows (negligible here).
                                            Some(((n0, p), cref, plane_c, extended)) => {
                                                let uv = [offset[0] * span_f, offset[1] * span_f];
                                                if *extended {
                                                    let dcx = if *plane_c { Fx::pow2(uv, span_e) } else { FX0 };
                                                    formula_perturb_fx(f, zr, *cref, dcx, p.apply_fx(uv, span_e), *n0, cfg, fbla, &mut fxstack, &mut pstack)
                                                } else {
                                                    let d = p.apply(uv, span_e);
                                                    let dc0 = if *plane_c { num_complex::Complex64::new(offset[0] * true_span, offset[1] * true_span) } else { num_complex::Complex64::new(0., 0.) };
                                                    formula_perturb_from(f, zr, *cref, dc0, num_complex::Complex64::new(d[0], d[1]), *n0, *n0, cfg, fbla, &mut pstack)
                                                }
                                            }
                                            None => formula_perturb(f, zr, [offset[0] * true_span, offset[1] * true_span], cfg, request.julia, fbla, &mut pstack),
                                        };
                                        (n, r, s, z, num_complex::Complex64::new(0., 0.))
                                    } else if formula_dd {
                                        // Double-double from the exact pixel coordinate (x, y are Dd).
                                        let pd = crate::formula::Cd::new(x, y);
                                        let kd = crate::formula::Cd::new(Dd::from(cfg.formula_z0[0]), Dd::from(cfg.formula_z0[1]));
                                        let (z0d, cd) = match request.julia {
                                            Some(j) => (pd, crate::formula::Cd::new(Dd::from(j[0]), Dd::from(j[1]))),
                                            None if cfg.formula_pixel_z => (pd, kd),
                                            None => (kd, pd),
                                        };
                                        let (n, r, s, z) = crate::formula::iterate_dd(f, z0d, cd, cfg.iterations, cfg.formula_bailout, eps, &mut ddstack);
                                        (n, r, s, z, num_complex::Complex64::new(0., 0.))
                                    } else if track {
                                        crate::formula::iterate_d(f, z0, c, request.julia.is_none() && !cfg.formula_pixel_z, cfg.iterations, cfg.formula_bailout, eps, &mut dual)
                                    } else {
                                        let (n, r, s, z) = crate::formula::iterate(f, z0, c, cfg.iterations, cfg.formula_bailout, eps, &mut stack);
                                        (n, r, s, z, num_complex::Complex64::new(0., 0.))
                                    };
                                    if state == crate::formula::State::Converged {
                                        // Hue from the root's angle (one band per basin), shade from speed.
                                        let root = (z.arg() / std::f64::consts::TAU + 0.5) * 60.;
                                        basin = Some(root + n as f64 - (r.max(1e-300).ln() / (2. * eps.ln())).clamp(0., 1.));
                                    }
                                    Some((n, r.max(4.), state != crate::formula::State::Bounded, [z.re, z.im], [fder.re, fder.im]))
                                } else {
                                    match (zref, skip) {
                                        (Some(zr), Some(sk)) => {
                                            let (u, v) = (offset[0] * span_f, offset[1] * span_f);
                                            match fx_table {
                                                Some(ft) => perturb_fx([u, v], span_e, pixel_exp, ft, zr, cfg.iterations, track, cancel, bla),
                                                None => perturb_deep([u, v], span_e, pixel_exp, sk, zr, cfg.iterations, track, cancel, bla),
                                            }
                                        }
                                        (Some(zr), None) => match bla {
                                            Some(t) => perturb_from([fx, fy], zr, cfg.iterations, track, cancel, [0.; 2], [0.; 2], 0, 0, 1., Some(t)),
                                            None => perturb([fx, fy], zr, cfg.iterations, track, cancel, series),
                                        },
                                        (None, _) => orbit(x, y, cfg.iterations, precision, request.julia, cancel, track),
                                    }
                                };
                                let Some((n, r, escaped, z, der)) = result else {
                                    return;
                                };
                                if !escaped {
                                    unresolved.fetch_add(1, Ordering::Relaxed);
                                } else {
                                    local_min = local_min.min(n);
                                    local_max = local_max.max(n);
                                }
                                let value = if let Some(v) = basin {
                                    v
                                } else if escaped && formula.is_some() {
                                    // Degree-agnostic smoothing against the formula's bailout.
                                    let b = cfg.formula_bailout.max(1.01).ln() * 2.;
                                    let v = n as f64 - (r.ln() / b).max(1.).log2();
                                    if v.is_finite() { v } else { n as f64 }
                                } else if escaped {
                                    let (colour_n, colour_r) = stable_colour(n, r, z, request.julia.unwrap_or([x.value(), y.value()]));
                                    smooth_value(colour_n, colour_r)
                                } else {
                                    f64::NAN
                                };
                                let (dir, de) = if escaped && track {
                                    geometry(z, der, if deep { 1. } else { pixel_size }, request.julia.is_some())
                                } else {
                                    ([0.; 2], f32::NAN)
                                };
                                // Below f64's replay range, replay the orbit by perturbation around
                                // the frame's reference (built-in z² + c, spans down to ~1e-300).
                                let replay_deep = cfg.span < TRAP_MIN_SPAN && !deep && formula.is_none() && request.julia.is_none() && zref.is_some();
                                let shallow = !deep && cfg.span >= TRAP_MIN_SPAN;
                                let stripe = if want_stripe && escaped && (shallow || replay_deep) {
                                    if replay_deep {
                                        let mut acc = StripeAcc::new(cfg.average, num_complex::Complex64::new(x.value(), y.value()));
                                        perturb_replay(zref.unwrap(), [fx, fy], n, |z| acc.add(z));
                                        acc.finish(value) as f32
                                    } else {
                                        stripe_average(formula, &mut stack, cfg, request.julia, [x.value(), y.value()], n, value) as f32
                                    }
                                } else {
                                    f32::NAN
                                };
                                let trap = match &cfg.trap {
                                    Some(tr) if escaped && replay_deep => {
                                        let mut best = f64::INFINITY;
                                        perturb_replay(zref.unwrap(), [fx, fy], n, |z| best = best.min(tr.distance([z.re, z.im])));
                                        best as f32
                                    }
                                    Some(tr) if escaped && shallow => {
                                        let p = [x.value(), y.value()];
                                        trap_distance(tr, formula, &mut stack, cfg, request.julia, p, n) as f32
                                    }
                                    _ => f32::NAN,
                                };
                                slots[sy * s + sx] = Some(Sample { value, dir, de, trap, stripe, angle: if escaped { z[1].atan2(z[0]) as f32 } else { f32::NAN }, period: if !escaped && r < 0. { -r as f32 } else { 0. } });
                            }
                            if probe && next == 4 {
                                let colours: Vec<Color32> = corners.iter().map(|&(a, b)| colour_pixel(&[slots[b * s + a].unwrap()], cfg, 0.)).collect();
                                let spread = |f: fn(&Color32) -> u8| { let v: Vec<u8> = colours.iter().map(f).collect(); v.iter().max().unwrap() - v.iter().min().unwrap() };
                                if spread(|c| c.r()) <= AA_TOLERANCE && spread(|c| c.g()) <= AA_TOLERANCE && spread(|c| c.b()) <= AA_TOLERANCE {
                                    // Flat: every other sample takes its nearest corner's value.
                                    for k in 0..s * s {
                                        if slots[k].is_none() {
                                            let (a, b) = (k % s, k / s);
                                            let c = corners[usize::from(a * 2 >= s) + 2 * usize::from(b * 2 >= s)];
                                            slots[k] = slots[c.1 * s + c.0];
                                        }
                                    }
                                } else {
                                    order.extend((0..s * s).map(|k| (k % s, k / s)).filter(|p| !corners.contains(p)));
                                }
                            }
                        }
                        cell.extend(slots.iter().map(|x| x.unwrap()));
                        *pixel = colour_pixel(&cell, cfg, 0.);
                        if keep {
                            fields.extend_from_slice(&cell);
                        }
                        cell.clear();
                    }
                    local.push((py, row, fields));
                    progress.fetch_add(1, Ordering::Relaxed);
                }
                min_escaped.fetch_min(local_min, Ordering::Relaxed);
                max_escaped.fetch_max(local_max, Ordering::Relaxed);
                finished.lock().unwrap().extend(local);
            });
        }
    });
    let per_row = w * request.samples * request.samples;
    let mut field_data = if keep { vec![Sample::default(); h * per_row] } else { vec![] };
    for (py, row, samples) in finished.into_inner().unwrap() {
        pixels[py * w..(py + 1) * w].copy_from_slice(&row);
        if keep {
            field_data[py * per_row..(py + 1) * per_row].copy_from_slice(&samples);
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".into());
    }
    if (cfg.relative_colour || cfg.histogram) && keep {
        pixels = colour_field(&Field { size: [w, h], samples: request.samples, tracked: track, data: field_data.clone() }, cfg).pixels;
    }
    Ok(Frame { ifs_backend: None,
        key: None,
        skipped: skip.map_or(series.map_or(0, |s| s.skip), |s| s.skip),
        image: ColorImage::new([w, h], pixels),
        field: keep.then(|| std::sync::Arc::new(Field { size: [w, h], samples: request.samples, tracked: track, data: field_data })),
        request,
        unresolved: unresolved.load(Ordering::Relaxed),
        escaped_iterations: (min_escaped.load(Ordering::Relaxed) != usize::MAX)
            .then(|| [min_escaped.load(Ordering::Relaxed), max_escaped.load(Ordering::Relaxed)]),
        elapsed: started.elapsed().as_secs_f64(),
    })
}
#[cfg(test)]
static FORCE_FX: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
static NO_FX_BLA: AtomicBool = AtomicBool::new(false);
fn no_fx_bla() -> bool {
    #[cfg(test)]
    {
        NO_FX_BLA.load(Ordering::Relaxed)
    }
    #[cfg(not(test))]
    {
        false
    }
}
/// Tests can force the extended-range loop to compare it against the f64 paths.
fn force_fx() -> bool {
    #[cfg(test)]
    {
        FORCE_FX.load(Ordering::Relaxed)
    }
    #[cfg(not(test))]
    {
        false
    }
}
/// Replay the first `n` iterations of a pixel (offset δc from the reference) by plain
/// perturbation with rebasing, calling `visit` with each z₁ … zₙ (exact to f64 at any depth the
/// reference supports).
fn perturb_replay(zref: &[Cx], dc: Cx, n: usize, mut visit: impl FnMut(num_complex::Complex64)) {
    let last = zref.len() - 1;
    let (mut dz, mut m) = ([0f64; 2], 0usize);
    for _ in 0..n {
        let a = [2. * zref[m][0] + dz[0], 2. * zref[m][1] + dz[1]];
        dz = [a[0] * dz[0] - a[1] * dz[1] + dc[0], a[0] * dz[1] + a[1] * dz[0] + dc[1]];
        m += 1;
        if m > last {
            m = 0;
            dz = [zref[last][0] + dz[0], zref[last][1] + dz[1]];
        }
        let z = [zref[m][0] + dz[0], zref[m][1] + dz[1]];
        visit(num_complex::Complex64::new(z[0], z[1]));
        if z[0] * z[0] + z[1] * z[1] < dz[0] * dz[0] + dz[1] * dz[1] {
            dz = z;
            m = 0;
        }
    }
}
/// Orbit average used by the Stripe layer channel (Ultra Fractal-style "average" colourings).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Average {
    /// Stripe average (Härkönen): ½·sin(5·arg z) + ½.
    #[default]
    Stripe,
    /// Triangle inequality average (Kerry Mitchell): where |zₙ| sits between ||zₙ₋₁|² − |c||
    /// and |zₙ₋₁|² + |c|.
    Triangle,
    /// Curvature average: |arg((zₙ − zₙ₋₁) / (zₙ₋₁ − zₙ₋₂))| / π.
    Curvature,
    /// External angle θ (Böttcher coordinate, in turns): arg zₙ unwrapped back from escape.
    /// Colour wraps around the set exactly along the external rays.
    ExternalAngle,
    /// Böttcher grid: bright lines along external rays at 1/64-turn steps and along
    /// equipotentials (one per iteration band).
    ExternalGrid,
}
/// Running orbit average (see `stripe_average`).
struct StripeAcc {
    kind: Average,
    c_abs: f64,
    prev: [num_complex::Complex64; 2],
    seen: usize,
    sum: f64,
    last: f64,
    count: usize,
    /// External-angle averages: arg zₖ / 2π for every step.
    args: Vec<f32>,
}
impl StripeAcc {
    fn new(kind: Average, c: num_complex::Complex64) -> Self {
        Self { kind, c_abs: c.norm(), prev: [c * 0.; 2], seen: 0, sum: 0., last: 0., count: 0, args: Vec::new() }
    }
    fn add(&mut self, z: num_complex::Complex64) {
        if !(z.re.is_finite() && z.im.is_finite()) {
            return;
        }
        if matches!(self.kind, Average::ExternalAngle | Average::ExternalGrid) {
            self.args.push((z.arg() / std::f64::consts::TAU) as f32);
            return;
        }
        let [p1, p2] = self.prev;
        let term = match self.kind {
            Average::Stripe => Some(0.5 * (STRIPE_DENSITY * z.arg()).sin() + 0.5),
            Average::Triangle if self.seen >= 1 => {
                let m = p1.norm_sqr();
                let (lo, hi) = ((m - self.c_abs).abs(), m + self.c_abs);
                (hi > lo).then(|| ((z.norm() - lo) / (hi - lo)).clamp(0., 1.))
            }
            Average::Curvature if self.seen >= 2 => {
                let (a, b) = (z - p1, p1 - p2);
                (b.norm_sqr() > 0.).then(|| (a / b).arg().abs() / std::f64::consts::PI)
            }
            _ => None,
        };
        self.prev = [z, p1];
        self.seen += 1;
        if let Some(t) = term.filter(|t| t.is_finite()) {
            self.last = t;
            self.sum += t;
            self.count += 1;
        }
    }
    fn finish(&self, smooth: f64) -> f64 {
        if matches!(self.kind, Average::ExternalAngle | Average::ExternalGrid) {
            // Unwrap: the angle of zₙ is 2ⁿθ; walk back halving, keeping the half that agrees
            // with the observed arg zₖ at each level.
            let Some(&last) = self.args.last() else { return f64::NAN };
            let mut t = (last as f64).rem_euclid(1.);
            for &a in self.args.iter().rev().skip(1) {
                let a = (a as f64).rem_euclid(1.);
                let (h0, h1) = (t / 2., t / 2. + 0.5);
                let dist = |x: f64| { let d = (x - a).rem_euclid(1.); d.min(1. - d) };
                t = if dist(h0) <= dist(h1) { h0 } else { h1 };
            }
            if self.kind == Average::ExternalAngle {
                return t;
            }
            // Grid: distance to the nearest 1/64 ray and to the nearest equipotential (integer
            // smooth iteration), as thin bright lines.
            let ray = { let x = t * 64.; (x - x.round()).abs() };
            let pot = if smooth.is_finite() { (smooth - smooth.round()).abs() } else { 0.5 };
            let line = |d: f64, w: f64| (1. - (d / w).min(1.)).powi(2);
            return line(ray, 0.06).max(line(pot, 0.06));
        }
        if self.count < 2 {
            return f64::NAN;
        }
        let with = self.sum / self.count as f64;
        let without = (self.sum - self.last) / (self.count - 1) as f64;
        let f = if smooth.is_finite() { (smooth - smooth.floor()).clamp(0., 1.) } else { 0. };
        without + (with - without) * f
    }
}
/// Stripe density (stripes per turn of arg z).
const STRIPE_DENSITY: f64 = 5.;
/// Stripe average over the first `n` iterations (replayed in f64), interpolated between the
/// averages without and with the last term by the smooth escape fraction.
#[allow(clippy::too_many_arguments)]
fn stripe_average(formula: Option<&crate::formula::Program>, stack: &mut Vec<num_complex::Complex64>, cfg: &Config, julia: Option<[f64; 2]>, p: [f64; 2], n: usize, smooth: f64) -> f64 {
    use num_complex::Complex64 as C;
    let pc = C::new(p[0], p[1]);
    let k = C::new(cfg.formula_z0[0], cfg.formula_z0[1]);
    let (mut z, c) = match (julia, formula) {
        (Some(j), _) => (pc, C::new(j[0], j[1])),
        (None, Some(_)) if cfg.formula_pixel_z => (pc, k),
        (None, Some(_)) => (k, pc),
        (None, None) => (C::new(0., 0.), pc),
    };
    let mut acc = StripeAcc::new(cfg.average, c);
    for i in 0..n.min(1_000_000) {
        z = match formula {
            Some(f) => f.eval_at(i, z, c, stack),
            None => z * z + c,
        };
        if !(z.re.is_finite() && z.im.is_finite()) {
            break;
        }
        acc.add(z);
    }
    acc.finish(smooth)
}
/// Closest approach to the trap over the first `n` iterations, replaying the orbit in f64
/// (built-in z² + c or the custom formula, Mandelbrot or Julia/Newton plane as configured).
fn trap_distance(trap: &Trap, formula: Option<&crate::formula::Program>, stack: &mut Vec<num_complex::Complex64>, cfg: &Config, julia: Option<[f64; 2]>, p: [f64; 2], n: usize) -> f64 {
    use num_complex::Complex64 as C;
    let pc = C::new(p[0], p[1]);
    let k = C::new(cfg.formula_z0[0], cfg.formula_z0[1]);
    let (mut z, c) = match (julia, formula) {
        (Some(j), _) => (pc, C::new(j[0], j[1])),
        (None, Some(_)) if cfg.formula_pixel_z => (pc, k),
        (None, Some(_)) => (k, pc),
        (None, None) => (C::new(0., 0.), pc),
    };
    let mut best = f64::INFINITY;
    for i in 0..n.min(1_000_000) {
        if i > 0 || julia.is_some() || formula.is_some() {
            best = best.min(trap.distance([z.re, z.im]));
        }
        z = match formula {
            Some(f) => f.eval_at(i, z, c, stack),
            None => z * z + c,
        };
        if !(z.re.is_finite() && z.im.is_finite()) {
            break;
        }
    }
    best
}
/// BLA table for a holomorphic, single-stage custom formula: per step A = ∂f/∂z, B = ∂f/∂c at
/// the reference, valid while the dropped quadratic term ½|f_zz||δz|² stays below ε|A||δz|,
/// i.e. |δz| < 2ε|A|/|f_zz| (f_zz by a difference of derivatives).
fn formula_bla(f: &crate::formula::Program, zref: &[num_complex::Complex64], cref: num_complex::Complex64, c_max: f64, cancel: &AtomicBool) -> Option<Bla> {
    let last = zref.len().saturating_sub(1);
    if last < 3 {
        return None;
    }
    let mut stack = Vec::with_capacity(16);
    let mut steps = Vec::with_capacity(last);
    for m in 1..last {
        if m % 4096 == 0 && cancel.load(Ordering::Relaxed) {
            return None;
        }
        let z = zref[m];
        let d = f.eval_dual(m, z, cref, &mut stack);
        let h = 1e-7 * z.norm().max(1e-3);
        let d2 = f.eval_dual(m, z + h, cref, &mut stack);
        let fzz = (d2.dz - d.dz).norm() / h;
        let a = d.dz.norm();
        let r = if fzz > 0. && fzz.is_finite() && a.is_finite() { (2. * BLA_EPSILON * a / fzz).min(1e300) } else { 0. };
        steps.push(BlaStep { a: [d.dz.re, d.dz.im], b: [d.dc.re, d.dc.im], r: if r.is_finite() { r } else { 0. } });
    }
    Bla::from_steps(steps, c_max, cancel)
}
impl Fx {
    fn conj(self) -> Fx {
        Fx { m: [self.m[0], -self.m[1]], e: self.e }
    }
    fn re_part(self) -> Fx {
        Fx { m: [self.m[0], 0.], e: self.e }.norm()
    }
    fn im_part(self) -> Fx {
        Fx { m: [self.m[1], 0.], e: self.e }.norm()
    }
    fn scale_c(self, k: num_complex::Complex64) -> Fx {
        Fx::from_c([k.re, k.im]).mul(self)
    }
}
/// One formula step on an extended-range delta (|δ| far below f64's range): op-by-op delta
/// rules as `Program::eval_pert`, with δ·δ products kept (they matter near zeros of the
/// reference) and transcendental functions linear in δ (exact at this scale). abs takes the
/// sign of the reference component, or |δ| where that component is exactly zero.
fn eval_pert_fx(f: &crate::formula::Program, n: usize, z: num_complex::Complex64, c: num_complex::Complex64, dz: Fx, dc: Fx, stack: &mut Vec<(num_complex::Complex64, Fx)>) -> Fx {
    use crate::formula::{Func, Op};
    use num_complex::Complex64 as C;
    stack.clear();
    for op in f.ops_at(n) {
        match *op {
            Op::Const(k) => stack.push((k, FX0)),
            Op::Z => stack.push((z, dz)),
            Op::Cv => stack.push((c, dc)),
            Op::Neg => {
                let a = stack.last_mut().unwrap();
                *a = (-a.0, a.1.scale(-1.));
            }
            Op::PowI(k) => {
                let a = stack.pop().unwrap();
                let (mut r, mut rd) = (C::new(1., 0.), FX0);
                let (mut b, mut bd) = a;
                let mut e = k.unsigned_abs();
                while e > 0 {
                    if e & 1 == 1 {
                        rd = rd.scale_c(b).add(bd.scale_c(r)).add(rd.mul(bd));
                        r *= b;
                    }
                    bd = bd.scale_c(b * 2.).add(bd.mul(bd));
                    b *= b;
                    e >>= 1;
                }
                if k < 0 {
                    rd = rd.scale_c(-C::new(1., 0.) / (r * r));
                    r = C::new(1., 0.) / r;
                }
                stack.push((r, rd));
            }
            Op::F(func) => {
                let (a, d) = stack.pop().unwrap();
                stack.push(match func {
                    Func::Abs => {
                        let comp = |x: f64, part: Fx| if x == 0. { Fx { m: [part.m[0].abs(), 0.], e: part.e } } else { part.scale(x.signum()) };
                        let re = comp(a.re, d.re_part());
                        let im = comp(a.im, d.im_part());
                        (C::new(a.re.abs(), a.im.abs()), re.add(im.scale_c(C::new(0., 1.))))
                    }
                    Func::Conj => (a.conj(), d.conj()),
                    Func::Re => (C::new(a.re, 0.), d.re_part()),
                    Func::Im => (C::new(a.im, 0.), d.im_part()),
                    Func::Norm => (C::new(a.norm_sqr(), 0.), d.scale_c(a.conj()).re_part().scale(2.).add(d.mul(d.conj()).re_part())),
                    Func::Sin => (a.sin(), d.scale_c(a.cos())),
                    Func::Cos => (a.cos(), d.scale_c(-a.sin())),
                    Func::Tan => (a.tan(), d.scale_c(C::new(1., 0.) / (a.cos() * a.cos()))),
                    Func::Sinh => (a.sinh(), d.scale_c(a.cosh())),
                    Func::Cosh => (a.cosh(), d.scale_c(a.sinh())),
                    Func::Exp => (a.exp(), d.scale_c(a.exp())),
                    Func::Log => (a.ln(), d.scale_c(C::new(1., 0.) / a)),
                    Func::Sqrt => (a.sqrt(), d.scale_c(C::new(0.5, 0.) / a.sqrt())),
                });
            }
            _ => {
                let (b, db) = stack.pop().unwrap();
                let (a, da) = stack.pop().unwrap();
                stack.push(match *op {
                    Op::Add => (a + b, da.add(db)),
                    Op::Sub => (a - b, da.add(db.scale(-1.))),
                    Op::Mul => (a * b, db.scale_c(a).add(da.scale_c(b)).add(da.mul(db))),
                    Op::Div => (a / b, da.scale_c(C::new(1., 0.) / b).add(db.scale_c(-a / (b * b)))),
                    _ => {
                        let v = a.powc(b);
                        (v, da.scale_c(v * b / a).add(db.scale_c(v * a.ln())))
                    }
                });
            }
        }
    }
    stack[0].1
}
/// Per-pixel continuation in extended range from iteration n0 (reference index n0) until δ is
/// inside f64's range, then the f64 formula loop. No rebasing is needed while |δ| ≪ |Z|.
#[allow(clippy::too_many_arguments)]
fn formula_perturb_fx(f: &crate::formula::Program, zref: &[num_complex::Complex64], cref: num_complex::Complex64, dc: Fx, mut dz: Fx, n0: usize, cfg: &Config, bla: Option<&Bla>, fxstack: &mut Vec<(num_complex::Complex64, Fx)>, stack: &mut Vec<(num_complex::Complex64, num_complex::Complex64)>) -> (usize, f64, crate::formula::State, num_complex::Complex64) {
    use num_complex::Complex64 as C;
    let last = zref.len() - 1;
    let b2 = cfg.formula_bailout * cfg.formula_bailout;
    let mut n = n0;
    while n < cfg.iterations && n < last {
        if dz.log2() > -900. {
            let d = dz.to_c();
            let dcf = dc.to_c();
            return formula_perturb_from(f, zref, cref, C::new(dcf[0], dcf[1]), C::new(d[0], d[1]), n, n, cfg, bla, stack);
        }
        let z = zref[n];
        if z.norm_sqr() > b2 {
            return (n, z.norm_sqr(), crate::formula::State::Escaped, z);
        }
        dz = eval_pert_fx(f, n, z, cref, dz, dc, fxstack);
        n += 1;
    }
    let z = zref[n.min(last)];
    (n, z.norm_sqr(), crate::formula::State::Bounded, z)
}
/// Real 2×2 matrix with extended-range entries (stored in `Fx` real parts).
#[derive(Clone, Copy, Debug)]
pub struct M2 {
    a: Fx,
    b: Fx,
    c: Fx,
    d: Fx,
}
impl M2 {
    fn r(x: f64) -> Fx {
        Fx::from_c([x, 0.])
    }
    /// From the images of 1 and i: columns (re, im).
    fn from_cols(c1: num_complex::Complex64, ci: num_complex::Complex64) -> M2 {
        M2 { a: Self::r(c1.re), b: Self::r(ci.re), c: Self::r(c1.im), d: Self::r(ci.im) }
    }
    fn mul(self, o: M2) -> M2 {
        M2 {
            a: self.a.mul(o.a).add(self.b.mul(o.c)),
            b: self.a.mul(o.b).add(self.b.mul(o.d)),
            c: self.c.mul(o.a).add(self.d.mul(o.c)),
            d: self.c.mul(o.b).add(self.d.mul(o.d)),
        }
    }
    fn add(self, o: M2) -> M2 {
        M2 { a: self.a.add(o.a), b: self.b.add(o.b), c: self.c.add(o.c), d: self.d.add(o.d) }
    }
    /// Largest |entry| as log2 (a bound on the operator norm up to a factor 2).
    fn log2(self) -> f64 {
        self.a.log2().max(self.b.log2()).max(self.c.log2()).max(self.d.log2()) + 1.
    }
    /// Apply to the vector (u, v)·2^e, keeping the extended range.
    fn apply_fx(self, uv: [f64; 2], e: i64) -> Fx {
        let u = Fx::pow2([uv[0], 0.], e);
        let v = Fx::pow2([uv[1], 0.], e);
        let re = self.a.mul(u).add(self.b.mul(v));
        let im = self.c.mul(u).add(self.d.mul(v));
        re.add(im.scale_c(num_complex::Complex64::new(0., 1.)))
    }
    /// Apply to the vector (u, v)·2^e, returning an f64 complex.
    fn apply(self, uv: [f64; 2], e: i64) -> [f64; 2] {
        let u = Fx::pow2([uv[0], 0.], e);
        let v = Fx::pow2([uv[1], 0.], e);
        let re = self.a.mul(u).add(self.b.mul(v)).to_c()[0];
        let im = self.c.mul(u).add(self.d.mul(v)).to_c()[0];
        [re, im]
    }
}
/// Extended-range linear skip for typed formulas below f64's range. While every pixel's δ is far
/// below 2^-900, δₙ = Pₙ·δ₀ to first order, with Pₙ the real 2×2 Jacobian product (so abs,
/// conj, re, im are handled too): Pₙ₊₁ = J_z·Pₙ + J_c (Mandelbrot plane, δ₀ = δc) or J_z·Pₙ
/// (Julia and Newton planes, δ₀ = the pixel's offset). Stops before δ could leave the linear
/// regime: the curvature radius 2ε|J|/|∂J| and, for abs, the smallest component magnitude its
/// arguments take (sign changes are nonlinear). Hybrid stages follow the iteration number.
fn formula_deep_skip(f: &crate::formula::Program, zref: &[num_complex::Complex64], cref: num_complex::Complex64, plane_c: bool, radius_log2: f64, cancel: &AtomicBool) -> Result<(usize, M2), String> {
    use num_complex::Complex64 as C;
    let mut stack = Vec::with_capacity(16);
    let zero = M2 { a: FX0, b: FX0, c: FX0, d: FX0 };
    let mut p = if plane_c { zero } else { M2::from_cols(C::new(1., 0.), C::new(0., 1.)) };
    let last = zref.len().saturating_sub(1);
    let (one, i) = (C::new(1., 0.), C::new(0., 1.));
    for n in 0..last {
        if n % 4096 == 0 && cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let size = p.log2() + radius_log2;
        if size > -900. {
            return Ok((n, p));
        }
        let z = zref[n];
        let d1 = f.eval_seeded(n, z, cref, one, one, &mut stack);
        let di = f.eval_seeded(n, z, cref, i, i, &mut stack);
        // Curvature: change of the Jacobian over a small step, against its size.
        let h = 1e-7 * z.norm().max(1e-3);
        let e1 = f.eval_seeded(n, z + h, cref, one, one, &mut stack);
        let curv = (e1.dz - d1.dz).norm() / h;
        let jn = d1.dz.norm().max(di.dz.norm());
        // While every δ is exactly zero (Mandelbrot plane, first step) nothing is nonlinear.
        if size.is_finite() {
            if curv > 0. && size > (2. * BLA_EPSILON * jn / curv).log2() {
                return Ok((n, p));
            }
            if size > f.abs_margin(n, z, cref).max(1e-300).log2() - 20. {
                return Ok((n, p));
            }
        }
        let jz = M2::from_cols(d1.dz, di.dz);
        p = jz.mul(p);
        if plane_c {
            p = p.add(M2::from_cols(d1.dc, di.dc));
        }
    }
    Ok((last, p))
}
/// Reference orbit of a custom formula at the view centre, in arbitrary precision (stored as
/// f64), starting from the configured z₀. Stops at the first escape.
/// Which plane a formula view samples: does the pixel set c (Mandelbrot-style) or the start z
/// (Julia panels and Newton planes, with c the Julia parameter or Start z₀)?
fn pixel_is_c(cfg: &Config, julia: Option<[f64; 2]>) -> bool {
    julia.is_none() && !cfg.formula_pixel_z
}
fn formula_reference(f: &crate::formula::Program, cfg: &Config, julia: Option<[f64; 2]>, cancel: &AtomicBool) -> Result<Vec<num_complex::Complex64>, String> {
    use crate::big::Big;
    let n = crate::big::limbs_for_log10(cfg.log10_span());
    let centre = (Big::parse(&cfg.center[0], n)?, Big::parse(&cfg.center[1], n)?);
    let k = julia.unwrap_or(cfg.formula_z0);
    let constant = (Big::from_f64(k[0], n), Big::from_f64(k[1], n));
    // Mandelbrot plane: c = centre, z₀ fixed. Julia/Newton plane: z₀ = centre, c fixed.
    let (mut z, c) = if pixel_is_c(cfg, julia) { (constant, centre) } else { (centre, constant) };
    let b2 = cfg.formula_bailout * cfg.formula_bailout;
    let mut out = Vec::with_capacity(cfg.iterations.min(1 << 16) + 1);
    for it in 0..=cfg.iterations {
        if it % 256 == 0 && cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let v = num_complex::Complex64::new(z.0.to_f64(), z.1.to_f64());
        out.push(v);
        if !(v.norm_sqr() <= b2) {
            break;
        }
        let next = f.eval_big(it, &z, &c, n);
        // A converged reference (root basins) stays put: stop storing once it repeats exactly.
        if cfg.formula_converge && next.0.same(&z.0) && next.1.same(&z.1) {
            break;
        }
        z = next;
    }
    Ok(out)
}
/// One pixel of a custom formula by perturbation around `zref` (δc = pixel offset). Rebases to
/// the start of the reference (z₀) when |z − z₀| < |δz| or the reference runs out, keeping
/// hybrid stages aligned (only at iterations divisible by the stage count).
#[allow(clippy::too_many_arguments)]
fn formula_perturb(f: &crate::formula::Program, zref: &[num_complex::Complex64], offset: [f64; 2], cfg: &Config, julia: Option<[f64; 2]>, bla: Option<&Bla>, stack: &mut Vec<(num_complex::Complex64, num_complex::Complex64)>) -> (usize, f64, crate::formula::State, num_complex::Complex64) {
    use num_complex::Complex64 as C;
    let offset = C::new(offset[0], offset[1]);
    let centre = crate::dd::Dd::parse(&cfg.center[0]).map(|x| x.value()).ok().zip(crate::dd::Dd::parse(&cfg.center[1]).map(|x| x.value()).ok()).map_or(C::new(0., 0.), |(a, b)| C::new(a, b));
    let k = julia.unwrap_or(cfg.formula_z0);
    let k = C::new(k[0], k[1]);
    // Mandelbrot plane: δc = offset, start δz = 0, c_ref = centre. Julia/Newton plane: every
    // pixel shares c (δc = 0) and starts δz = offset from the reference start (the centre).
    let (cref, dc, dz) = if pixel_is_c(cfg, julia) { (centre, offset, C::new(0., 0.)) } else { (k, C::new(0., 0.), offset) };
    formula_perturb_from(f, zref, cref, dc, dz, 0, 0, cfg, bla, stack)
}
/// The formula perturbation loop from iteration n0 at reference index m0 with δz = dz.
#[allow(clippy::too_many_arguments)]
fn formula_perturb_from(f: &crate::formula::Program, zref: &[num_complex::Complex64], cref: num_complex::Complex64, dc: num_complex::Complex64, mut dz: num_complex::Complex64, m0: usize, n0: usize, cfg: &Config, bla: Option<&Bla>, stack: &mut Vec<(num_complex::Complex64, num_complex::Complex64)>) -> (usize, f64, crate::formula::State, num_complex::Complex64) {
    use num_complex::Complex64 as C;
    let start = zref[0];
    let b2 = cfg.formula_bailout * cfg.formula_bailout;
    let converge = if cfg.formula_converge { 1e-12 } else { 0. };
    let last = zref.len() - 1;
    let stages = f.stage_count();
    let mut m = m0.min(zref.len() - 1);
    let mut n = n0;
    let mut armed = bla.is_some();
    while n < cfg.iterations {
        if armed {
            match bla.unwrap().lookup(m, dz.norm_sqr(), cfg.iterations - n) {
                Some((s, len)) => {
                    dz = C::new(s.a[0], s.a[1]) * dz + C::new(s.b[0], s.b[1]) * dc;
                    m += len;
                    n += len;
                    continue;
                }
                None if m > 0 && (m - 1) % 2 == 0 => armed = false,
                None => {}
            }
        }
        let z = zref[m] + dz;
        let r = z.norm_sqr();
        if r > b2 || !r.is_finite() {
            return (n, if r.is_finite() { r } else { b2 * b2 }, crate::formula::State::Escaped, z);
        }
        // z − start without cancellation: (Zₘ − start) + δz, exact δz when m = 0.
        let from_start = (zref[m] - start) + dz;
        if (m == last || from_start.norm_sqr() < dz.norm_sqr()) && n % stages == 0 {
            dz = from_start;
            m = 0;
            armed = bla.is_some();
        }
        let before = zref[m] + dz;
        dz = f.eval_pert(n, zref[m], cref, dz, dc, stack);
        if converge > 0. {
            let next = zref[(m + 1).min(last)] + dz;
            let d = (next - before).norm_sqr();
            if d < converge {
                return (n, d, crate::formula::State::Converged, next);
            }
        }
        m += 1;
        n += 1;
        if m > last {
            // Past the end (escaped or converged reference): continue from the start.
            m = 0;
            dz = (zref[last] - start) + dz;
        }
    }
    let z = zref[m.min(last)] + dz;
    (cfg.iterations, z.norm_sqr(), crate::formula::State::Bounded, z)
}
/// Largest single render request (per side, total pixels).
const MAX_SIDE: usize = 4096;
const MAX_PIXELS: usize = 9_000_000;
/// Largest live preview: 8K in either orientation.
pub const MAX_PREVIEW_SIDE: usize = 7680;
pub const MAX_PREVIEW_PIXELS: usize = 7680 * 4320;
/// Whether one `render` call accepts this size; larger frames go through `render_tiled`.
pub fn fits_single(size: [usize; 2]) -> bool {
    size[0] <= MAX_SIDE && size[1] <= MAX_SIDE && size[0] * size[1] <= MAX_PIXELS
}
/// A live preview too large for one `render` call, rendered by tiles. No field is retained,
/// so colour edits re-render, and the unresolved count is not available.
pub fn render_large_preview(request: Request, cancel: &AtomicBool, progress: &AtomicUsize) -> Result<Frame, String> {
    request.config.validate()?;
    if request.sieve.is_some() {
        return Err("This view supports previews up to 4096 px per side and 9 megapixels".into());
    }
    let started = std::time::Instant::now();
    let image = render_tiled(request.clone(), 2048, cancel, progress)?;
    Ok(Frame { ifs_backend: None, skipped: 0, image, field: None, key: None, request, unresolved: 0, escaped_iterations: None, elapsed: started.elapsed().as_secs_f64() })
}
/// Largest tiled final image (per side, total pixels).
pub const MAX_TILED_SIDE: usize = 16384;
pub const MAX_TILED_PIXELS: usize = 200_000_000;
/// Render a frame of any size up to 16384 px / 200 MP by tiles: each tile is an exact sub-view
/// (centre shifted with full-precision arithmetic, span scaled), so tiles join seamlessly at any
/// depth. Frames that fit one request render directly. `tile` is the tile side.
pub fn render_tiled(request: Request, tile: usize, cancel: &AtomicBool, progress: &AtomicUsize) -> Result<ColorImage, String> {
    let [w, h] = request.size;
    let s = request.samples.max(1);
    let fits = w <= MAX_SIDE && h <= MAX_SIDE && w * h <= MAX_PIXELS && (request.config.raymarch.is_none() && request.config.ifs.is_none() && request.config.lyapunov.is_none() && request.config.buddhabrot.is_none() || (w * s <= MAX_SIDE && h * s <= MAX_SIDE));
    if fits && tile >= w.max(h) {
        return Ok(render(request, cancel, progress)?.image);
    }
    if w > MAX_TILED_SIDE || h > MAX_TILED_SIDE || w * h > MAX_TILED_PIXELS {
        return Err(format!("Tiled renders reach {MAX_TILED_SIDE} px per side and {} megapixels", MAX_TILED_PIXELS / 1_000_000));
    }
    let cfg = &request.config;
    if cfg.relative_colour || cfg.histogram {
        return Err("Relative-to-frame and histogram colouring depend on the whole frame, so they are not available for tiled (very large) renders; untick them or choose a smaller size".into());
    }
    if cfg.raymarch.is_some() || request.sphere.is_some() || request.exp_band.is_some() {
        return Err("Very large (tiled) renders support pixel-plane views (escape-time, formulas, IFS, Lyapunov), not the 3D camera or sphere mapping".into());
    }
    let tile = tile.clamp(64, 2048);
    let mut pixels = vec![Color32::BLACK; w * h];
    let log10 = cfg.log10_span();
    for ty in (0..h).step_by(tile) {
        for tx in (0..w).step_by(tile) {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            let (tw, th) = (tile.min(w - tx), tile.min(h - ty));
            // Tile centre relative to the frame centre, in units of the frame width.
            let ox = (tx as f64 + tw as f64 / 2.) / w as f64 - 0.5;
            let oy = (0.5 - (ty as f64 + th as f64 / 2.) / h as f64) * h as f64 / w as f64;
            let mut sub = request.clone();
            sub.size = [tw, th];
            sub.config.shift(ox, oy)?;
            sub.config.set_log10_span(log10 + (tw as f64 / w as f64).log10());
            let image = render(sub, cancel, &AtomicUsize::new(0))?.image;
            for y in 0..th {
                pixels[(ty + y) * w + tx..(ty + y) * w + tx + tw].copy_from_slice(&image.pixels[y * tw..(y + 1) * tw]);
            }
            progress.fetch_add(th * tw / w.max(1), Ordering::Relaxed);
        }
    }
    Ok(ColorImage::new([w, h], pixels))
}
/// Custom-formula frame on the GPU; colour values follow the CPU formula path exactly
/// (degree-agnostic smoothing, root basins). Ok(None) = GPU unavailable.
fn render_gpu_formula(request: &Request, f: &crate::formula::Program, center: [f64; 2], started: std::time::Instant, cancel: &AtomicBool, progress: &AtomicUsize) -> Result<Option<Frame>, String> {
    let cfg = &request.config;
    let [w, h] = request.size;
    let s = request.samples;
    let pixel_c = request.julia.is_none() && !cfg.formula_pixel_z;
    let k = request.julia.unwrap_or(cfg.formula_z0);
    let converge = if cfg.formula_converge { 1e-12 } else { 0. };
    let job = crate::gpu::FormulaJob { size: [w, h], samples: s, center, span: cfg.span, k, pixel_c, bailout: cfg.formula_bailout, converge, limit: cfg.iterations };
    let Some(raw) = crate::gpu::formula(f, &job, cancel, progress) else {
        return if cancel.load(Ordering::Relaxed) { Err("Cancelled".into()) } else { Ok(None) };
    };
    let (mut unresolved, mut lo, mut hi) = (0, usize::MAX, 0);
    let mut data = Vec::with_capacity(raw.len());
    for &(n, r, state, z) in &raw {
        let value = match state {
            2 => {
                let root = ((z[1].atan2(z[0])) / std::f64::consts::TAU + 0.5) * 60.;
                root + n as f64 - (r.max(1e-300).ln() / (2. * (1e-12f64).ln())).clamp(0., 1.)
            }
            1 => {
                lo = lo.min(n);
                hi = hi.max(n);
                let b = cfg.formula_bailout.max(1.01).ln() * 2.;
                let v = n as f64 - (r.max(4.).ln() / b).max(1.).log2();
                if v.is_finite() { v } else { n as f64 }
            }
            _ => {
                unresolved += 1;
                f64::NAN
            }
        };
        let escaped = state != 0;
        data.push(Sample { value, dir: [0.; 2], de: f32::NAN, trap: f32::NAN, stripe: f32::NAN, angle: if escaped { z[1].atan2(z[0]) as f32 } else { f32::NAN }, period: 0. });
    }
    let field = Field { size: [w, h], samples: s, tracked: false, data };
    let image = colour_field(&field, cfg);
    let keep = w * h * s * s <= MAX_FIELD_SAMPLES;
    Ok(Some(Frame { ifs_backend: None, key: None, skipped: 0, image, field: keep.then(|| std::sync::Arc::new(field)), request: request.clone(), unresolved, escaped_iterations: (lo != usize::MAX).then_some([lo, hi]), elapsed: started.elapsed().as_secs_f64() }))
}
/// Box-filter an image rendered at `s`× resolution down to `size`, averaging in linear light.
fn downsample(big: &ColorImage, size: [usize; 2], s: usize) -> ColorImage {
    if s <= 1 {
        return big.clone();
    }
    let [w, h] = size;
    let mut pixels = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let mut rgb = [0f64; 3];
            for sy in 0..s {
                for sx in 0..s {
                    let c = big.pixels[(y * s + sy) * w * s + x * s + sx];
                    rgb[0] += linear(c.r());
                    rgb[1] += linear(c.g());
                    rgb[2] += linear(c.b());
                }
            }
            let n = (s * s) as f64;
            pixels.push(Color32::from_rgb(srgb(rgb[0] / n), srgb(rgb[1] / n), srgb(rgb[2] / n)));
        }
    }
    ColorImage::new(size, pixels)
}
/// Dense frame on the GPU (see `gpu.rs`); colouring and the retained field are built here so
/// they match the CPU path. Ok(None) = GPU unavailable, fall back to the CPU.
fn gpu_samples_agree(raw: &[crate::gpu::Raw], zref: &[[f64;2]], request: &Request, cancel: &AtomicBool) -> bool {
    let [w,h] = request.size;
    let s = request.samples;
    let track = needs_derivatives(&request.config);
    // A sampled quality guard, not a certified bound for untested pixels. A
    // detected disagreement rejects the WHOLE GPU frame, never blends bad pixels.
    for gy in 0..8 {
        for gx in 0..8 {
            let (px,py) = (((2*gx+1)*w/16).min(w-1),((2*gy+1)*h/16).min(h-1));
            let sub = (gx+gy)%(s*s);
            let dc = [((px as f64+((sub%s) as f64+0.5)/s as f64)/w as f64-0.5)*request.config.span,
                (0.5-(py as f64+((sub/s) as f64+0.5)/s as f64)/h as f64)*request.config.span*h as f64/w as f64];
            let Some(cpu) = perturb(dc,zref,request.config.iterations,track,cancel,None) else {return false;};
            let gpu = raw[(py*w+px)*s*s+sub];
            if (cpu.0,cpu.2)!=(gpu.0,gpu.2) {return false;}
            if cpu.2 {
                if !gpu.1.is_finite() || (smooth_value(cpu.0,cpu.1)-smooth_value(gpu.0,gpu.1)).abs()>0.01 {return false;}
                if track {
                    let der = cscale(cpu.4,request.config.span/w as f64);
                    let err = (der[0]-gpu.4[0]).hypot(der[1]-gpu.4[1])/cabs(der).max(1e-200);
                    if !err.is_finite() || err>0.005 {return false;}
                }
            }
        }
    }
    true
}
fn render_gpu(request: &Request, zref: &[[f64; 2]], started: std::time::Instant, cancel: &AtomicBool, progress: &AtomicUsize, cache: Option<&mut ReferenceCache>) -> Result<Option<Frame>, String> {
    let cfg = &request.config;
    let [w, h] = request.size;
    let s = request.samples;
    let track = needs_derivatives(cfg);
    let Some(raw) = crate::gpu::perturb_reusing(zref, request.size, s, cfg.span, cfg.iterations, track, cfg.bla && cfg.quadratic_skipping, cache.map(|c| &mut c.gpu_shortcuts), cancel, progress) else {
        return if cancel.load(Ordering::Relaxed) { Err("Cancelled".into()) } else { Ok(None) };
    };
    if !gpu_samples_agree(&raw,zref,request,cancel) {
        return if cancel.load(Ordering::Relaxed) {Err("Cancelled".into())} else {Ok(None)};
    }
    let center = [Dd::parse(&cfg.center[0])?.value(), Dd::parse(&cfg.center[1])?.value()];
    let (mut unresolved, mut lo, mut hi) = (0, usize::MAX, 0);
    let mut data = Vec::with_capacity(raw.len());
    for (i, &(n, r, escaped, z, der)) in raw.iter().enumerate() {
        let (pix, sub) = (i / (s * s), i % (s * s));
        let (px, py) = (pix % w, pix / w);
        let fx = ((px as f64 + ((sub % s) as f64 + 0.5) / s as f64) / w as f64 - 0.5) * cfg.span;
        let fy = (0.5 - (py as f64 + ((sub / s) as f64 + 0.5) / s as f64) / h as f64) * cfg.span * h as f64 / w as f64;
        let value = if escaped {
            lo = lo.min(n);
            hi = hi.max(n);
            let (cn, cr) = stable_colour(n, r, z, [center[0] + fx, center[1] + fy]);
            smooth_value(cn, cr)
        } else {
            unresolved += 1;
            f64::NAN
        };
        let (dir, de) = if escaped && track { geometry(z, der, 1., false) } else { ([0.; 2], f32::NAN) };
        data.push(Sample { value, dir, de, trap: f32::NAN, stripe: f32::NAN, angle: if escaped { z[1].atan2(z[0]) as f32 } else { f32::NAN }, period: if !escaped && r < 0. { -r as f32 } else { 0. } });
    }
    let field = Field { size: [w, h], samples: s, tracked: track, data };
    let image = colour_field(&field, cfg);
    let keep = w * h * s * s <= MAX_FIELD_SAMPLES;
    Ok(Some(Frame { ifs_backend: None,
        key: None,
        skipped: 0,
        image,
        field: keep.then(|| std::sync::Arc::new(field)),
        request: request.clone(),
        unresolved,
        escaped_iterations: (lo != usize::MAX).then_some([lo, hi]),
        elapsed: started.elapsed().as_secs_f64(),
    }))
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Plan {
    pub start: Config,
    pub frames: usize,
}
impl Plan {
    pub fn sample(&self, index: usize) -> Result<Config, String> {
        if self.frames < 2 {
            return Err("A flight needs at least two frames".into());
        }
        if index >= self.frames - 1 {
            let mut c = self.start.clone();
            c.center = c.target.clone();
            c.span = c.target_span;
            if c.flight_auto_iterations {
                c.iterations = (self.start.iterations
                    + ((self.start.span / c.span).log10().max(0.) * 400.) as usize)
                    .min(MAX_ITERATIONS);
            }
            return Ok(c);
        }
        let t = index.min(self.frames - 1) as f64 / (self.frames - 1) as f64;
        let mut c = self.start.clone();
        c.span = (self.start.span.ln() * (1. - t) + self.start.target_span.ln() * t)
            .exp()
            .clamp(MIN_SPAN, 20.);
        let denominator = self.start.span - self.start.target_span;
        let remaining = if denominator != 0. {
            ((c.span - self.start.target_span) / denominator).clamp(0., 1.)
        } else {
            1. - t
        };
        for k in 0..2 {
            c.center[k] = crate::big::decimal_lerp(&self.start.target[k], &self.start.center[k], remaining, c.span)?;
        }
        if c.flight_auto_iterations {
            c.iterations = (self.start.iterations
                + ((self.start.span / c.span).log10().max(0.) * 400.) as usize)
                .min(MAX_ITERATIONS);
        }
        Ok(c)
    }
}
pub struct State {
    /// Shared only by the background renders of one live Dive (including previews).
    pub dive_cache: Option<Arc<std::sync::Mutex<ReferenceCache>>>,
    /// A measuring tool owns the mouse: no drag-panning.
    pub tool_active: bool,
    /// Resize debounce: last panel size seen and when it last changed (seconds).
    pub resize_seen: [f32; 2],
    pub resized_at: f64,
    /// Formula editor draft and the applied value it was based on; never persisted or rendered.
    pub formula_draft: Option<(String, String)>,
    pub inspection: Option<Inspection>,
    /// One-line status shown over the dense image by the viewport.
    pub overlay: String,
    pub rendered_image: Option<ColorImage>,
    /// Calculation results of the last frame, for instant recolouring.
    pub field: Option<std::sync::Arc<Field>>,
    /// Coarse preview of the frame being rendered (progressive display).
    pub coarse_rx: Option<mpsc::Receiver<Frame>>,
    /// Background recolour of a large retained field.
    pub recolour_rx: Option<mpsc::Receiver<(Request, ColorImage)>>,
    /// Seconds the last full frame took; slow frames get a coarse preview first.
    pub last_elapsed: f64,
    pub failed: Option<Request>,
    pub orbit_running: bool,
    pub rx: Option<mpsc::Receiver<Result<Frame, String>>>,
    pub pending: Option<Request>,
    pub drag: Option<eframe::egui::Pos2>,
    pub cancel: Arc<AtomicBool>,
    pub progress: Arc<AtomicUsize>,
    pub texture: Option<eframe::egui::TextureHandle>,
    pub last: Option<Request>,
    pub status: String,
    pub force: bool,
    pub plan: Option<Plan>,
    pub pilot_frame: usize,
    pub pilot_running: bool,
    pub batch_rx: Option<mpsc::Receiver<String>>,
    pub batch_cancel: Arc<AtomicBool>,
    pub batch_busy: bool,
    /// 3D fly camera: speed (multiples of the surface distance per second), walk mode with
    /// gravity, pawn height and vertical velocity.
    pub fly_speed: f64,
    pub walk: bool,
    pub pawn_height: f64,
    pub fall: f64,
}
impl Default for State {
    fn default() -> Self {
        Self {
            dive_cache: None,
            tool_active: false,
            resize_seen: [0.; 2],
            resized_at: f64::NEG_INFINITY,
            formula_draft: None,
            inspection: None,
            overlay: String::new(),
            rendered_image: None,
            field: None,
            coarse_rx: None,
            recolour_rx: None,
            last_elapsed: 0.,
            failed: None,
            orbit_running: false,
            rx: None,
            pending: None,
            drag: None,
            cancel: Arc::new(AtomicBool::new(false)),
            progress: Arc::new(AtomicUsize::new(0)),
            texture: None,
            last: None,
            status: String::new(),
            force: false,
            plan: None,
            pilot_frame: 0,
            pilot_running: false,
            batch_rx: None,
            batch_cancel: Arc::new(AtomicBool::new(false)),
            batch_busy: false,
            fly_speed: 1.,
            walk: false,
            pawn_height: 0.02,
            fall: 0.,
        }
    }
}
impl Drop for State {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.batch_cancel.store(true, Ordering::Relaxed);
    }
}
pub fn poll_batch(state: &mut State) {
    if let Some(rx) = &state.batch_rx {
        loop {
            match rx.try_recv() {
                Ok(message) => {
                    if let Some(done) = message.strip_prefix("DONE ") {
                        state.status = done.into();
                        state.batch_busy = false;
                    } else {
                        state.status = message;
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    if state.batch_busy {
                        state.status="Pre-render worker stopped unexpectedly; finished frames remain on disk".into();
                        state.batch_busy = false;
                    }
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
    }
}
pub fn start_surface_batch(
    state: &mut State,
    view: crate::View,
    data: crate::math::Dataset,
) -> Result<(), String> {
    view.detail.validate()?;
    if state.batch_busy {
        return Err("A pre-render job is already running for this panel".into());
    }
    if data.rows.is_empty() {
        return Err("Generate geometry first".into());
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let path = crate::root().join(format!("surface-flight-{stamp}"));
    std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    std::fs::write(
        path.join("view.json"),
        serde_json::to_vec_pretty(&view).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    let (tx, rx) = mpsc::channel();
    state.batch_cancel = Arc::new(AtomicBool::new(false));
    let cancel = state.batch_cancel.clone();
    state.batch_rx = Some(rx);
    state.batch_busy = true;
    std::thread::spawn(move || {
        let count = view.detail.flight_frames;
        let result = (|| -> Result<(), String> {
            for i in 0..count {
                if cancel.load(Ordering::Relaxed) {
                    return Err("Cancelled".into());
                }
                let mut frame = view.clone();
                frame.yaw += std::f64::consts::TAU * i as f64 / (count - 1) as f64;
                let [w, h] = frame.detail.output_size;
                let rect = eframe::egui::Rect::from_min_size(
                    eframe::egui::Pos2::ZERO,
                    eframe::egui::Vec2::new(w as f32, h as f32),
                );
                let (_, items) = crate::visual::scene(&data, &frame.settings, &frame, rect);
                let mut buffer = crate::render3d::Buffer::new(w, h, frame.visual.background);
                buffer.draw(&items);
                let bytes: Vec<_> = buffer
                    .image
                    .pixels
                    .iter()
                    .flat_map(|c| c.to_srgba_unmultiplied())
                    .collect();
                image::save_buffer(
                    path.join(format!("frame-{i:05}.png")),
                    &bytes,
                    w as u32,
                    h as u32,
                    image::ColorType::Rgba8,
                )
                .map_err(|e| e.to_string())?;
                std::fs::write(
                    path.join(format!("frame-{i:05}.json")),
                    serde_json::to_vec_pretty(&frame).unwrap(),
                )
                .map_err(|e| e.to_string())?;
                let _ = tx.send(format!("Pre-rendered 3D orbit {}/{}", i + 1, count));
            }
            Ok(())
        })();
        let message = match result {
            Ok(()) => format!("Complete: {}", path.display()),
            Err(e) => format!("{e}; finished frames retained: {}", path.display()),
        };
        let _ = std::fs::write(path.join("status.txt"), &message);
        let _ = tx.send(format!("DONE {message}"));
    });
    Ok(())
}
pub fn request(
    c: &Config,
    size: [usize; 2],
    source: Source,
    julia: [f64; 2],
    samples: usize,
) -> Request {
    Request {
        sphere: None,
        exp_band: None,
        sieve: crate::sieves::applies(source).then_some(source),
        config: c.clone(),
        size,
        julia: if source == Source::Julia {
            Some(julia)
        } else {
            None
        },
        samples,
    }
}
pub fn save_frame(frame: &Frame, path: &std::path::Path) -> Result<(), String> {
    let bytes: Vec<u8> = frame
        .image
        .pixels
        .iter()
        .flat_map(|c| c.to_srgba_unmultiplied())
        .collect();
    image::save_buffer(
        path,
        &bytes,
        frame.image.size[0] as u32,
        frame.image.size[1] as u32,
        image::ColorType::Rgba8,
    )
    .map_err(|e| e.to_string())?;
    std::fs::write(
        path.with_extension("json"),
        serde_json::to_vec_pretty(&frame.request).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}
pub fn start_batch(
    state: &mut State,
    config: Config,
    source: Source,
    julia: [f64; 2],
    sequence: bool,
) -> Result<(), String> {
    config.validate()?;
    if state.batch_busy {
        return Err("A pre-render job is already running for this panel".into());
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let path = crate::root().join(format!("render-{stamp}"));
    std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    let plan = Plan {
        frames: if sequence { config.flight_frames } else { 2 },
        start: config.clone(),
    };
    std::fs::write(
        path.join("plan.json"),
        serde_json::to_vec_pretty(&serde_json::json!({"kind":if sequence{"zoom_flight"}else{"still"},"source":source,"julia_parameter":julia,"plan":plan,"formula":"z[n+1] = z[n]^2 + c; strict escape radius 2 for Mandelbrot"})).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    let (tx, rx) = mpsc::channel();
    state.batch_cancel = Arc::new(AtomicBool::new(false));
    let cancel = state.batch_cancel.clone();
    state.batch_rx = Some(rx);
    state.batch_busy = true;
    std::thread::spawn(move || {
        let count = if sequence { config.flight_frames } else { 1 };
        let result = (|| -> Result<(), String> {
            for i in 0..count {
                let config = if sequence {
                    plan.sample(i)?
                } else {
                    config.clone()
                };
                let frame = render(
                    request(
                        &config,
                        config.output_size,
                        source,
                        julia,
                        config.supersample,
                    ),
                    &cancel,
                    &AtomicUsize::new(0),
                )?;
                save_frame(&frame, &path.join(format!("frame-{i:05}.png")))?;
                let _ = tx.send(format!("Pre-rendered {}/{} frames", i + 1, count));
            }
            Ok(())
        })();
        let message = match result {
            Ok(()) => format!("Complete: {}", path.display()),
            Err(e) => format!("{e}; saved frames retained: {}", path.display()),
        };
        let _ = std::fs::write(path.join("status.txt"), &message);
        let _ = tx.send(format!("DONE {message}"));
    });
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn home_reset_frames_whole_mandelbrot_after_extended_zoom() {
        let mut app = crate::App::default();
        app.experiment.views[0].detail.enabled = true;
        app.experiment.views[0].detail.center = ["0".into(),"1".into()];
        app.experiment.views[0].detail.set_log10_span(-250012.);
        app.experiment.views[0].detail.palette_offset = 0.2;
        app.panels[0].canvas = [1280,720];
        app.panels[0].detail.pilot_running = true;
        app.run(crate::palette::Cmd::Fit,&eframe::egui::Context::default());
        let cfg = &app.experiment.views[0].detail;
        cfg.validate().unwrap();
        assert_eq!(cfg.span_decades,0);
        assert!(!app.panels[0].detail.pilot_running);
        assert_eq!(cfg.palette_offset,0.2);
        let req = request(cfg,[1280,720],Source::Mandelbrot,[0.,0.],1);
        let top_left = req.coordinate(0.,0.).unwrap();
        let bottom_right = req.coordinate(1280.,720.).unwrap();
        assert!(top_left[0].value() < -2. && bottom_right[0].value() > 0.5);
        assert!(top_left[1].value() > 1.2 && bottom_right[1].value() < -1.2);
        assert_ne!(req.precision(),Precision::Perturbation);
        let mut julia = cfg.clone(); julia.reset_full_view(1.,true);
        assert_eq!(julia.center,["0","0"]);
    }
    #[test]
    fn extended_scaling_matches_arbitrary_precision_pixel() {
        let stop = AtomicBool::new(false);
        let zref = reference_orbit_log(&["0".into(), "1".into()], -362., 4000, &stop).unwrap();
        let skip = deep_skip(&zref, 4000, -1200., &stop).unwrap();
        // A real pixel offset below f64 range, verified by an independent Big orbit.
        let real = crate::big::Big::from_f64(1., 24).mul_pow2(-1200, 24).decimal(410);
        let direct = reference_orbit_log(&[real, "1".into()], -362., 4000, &stop).unwrap();
        let pixel = perturb_deep([1., 0.], -1200, -1200, &skip, &zref, 4000, true, &stop, None).unwrap();
        assert!(pixel.2);
        assert_eq!(pixel.0, direct.len() - 1);
        let expected = direct.last().unwrap();
        assert!((pixel.3[0] - expected[0]).hypot(pixel.3[1] - expected[1]) < 1e-10);
        assert!(pixel.4.iter().all(|v| v.is_finite()));
        assert!(cabs(pixel.4) > 0.);
    }
    #[test]
    fn diagnostics_preserve_failed_and_cancelled_attempts() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("exports/flicker-audit");
        let mut log = DiagnosticsLog::create(&dir.join("failure.mp4")).unwrap();
        let request = Request { sphere: None, exp_band: None, sieve: None, config: Config::default(), size: [48, 32], julia: None, samples: 1 };
        let frame = log.render(request.clone(), 7, 2, &AtomicBool::new(false)).unwrap();
        assert_eq!(frame.diagnostics()["samples"], 1536);
        let mut invalid = request.clone();
        invalid.size = [0, 0];
        assert!(log.render(invalid, 8, 2, &AtomicBool::new(false)).is_err());
        assert!(log.render(request, 9, 2, &AtomicBool::new(true)).is_err());
        assert!(log.finish(Err("test cancellation".into())).is_err());
        let rows: Vec<serde_json::Value> = std::fs::read_to_string(&log.path).unwrap().lines()
            .map(|s| serde_json::from_str(s).unwrap()).collect();
        assert_eq!(rows.iter().filter(|r| r["event"] == "panel_rendered").count(), 1);
        assert_eq!(rows.iter().filter(|r| r["event"] == "panel_error").count(), 2);
        assert_eq!(rows.last().unwrap()["event"], "finish");
    }
    #[test]
    fn audit_flicker_sequence() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("exports/flicker-audit");
        std::fs::create_dir_all(&dir).unwrap();
        let stop = AtomicBool::new(false);
        let mut rows = Vec::new();
        for depth in [279., 280., 280.01].into_iter().chain((281..601).map(|d| d as f64)) {
            let mut cfg = Config { enabled: true, center: ["0".into(), "1".into()], iterations: 12000, ..Config::default() };
            cfg.set_log10_span(-depth);
            let frame = render(Request { sphere: None, exp_band: None, sieve: None, config: cfg, size: [48, 32], julia: None, samples: 1 }, &stop, &AtomicUsize::new(0)).unwrap();
            let row = frame.diagnostics();
            assert_eq!(frame.unresolved, 0, "c=i depth {depth}: exterior samples lost");
            assert!(frame.image.pixels.iter().any(|p| *p != frame.image.pixels[0]), "uniform frame at depth {depth}");
            rows.push(row);
            let bytes: Vec<u8> = frame.image.pixels.iter().flat_map(|p| [p.r(),p.g(),p.b(),255]).collect();
            image::save_buffer(dir.join(format!("depth-{depth}.png")), &bytes, 48, 32, image::ColorType::Rgba8).unwrap();
        }
        std::fs::write(dir.join("after.json"), serde_json::to_vec_pretty(&rows).unwrap()).unwrap();
    }
    #[test]
    #[ignore = "bench: cargo test --release bench_record_depth -- --ignored --nocapture"]
    fn bench_record_depth() {
        let stop = AtomicBool::new(false);
        for l in [-1000., -10_000., -250_010.] {
            let mut cfg = Config { enabled: true, center: ["0".into(), "1".into()], iterations: 1_400_000, relief: 0.4, edges: 0.3, ..Config::default() };
            cfg.set_log10_span(l);
            let f = render(Request { sphere: None, exp_band: None, sieve: None, config: cfg, size: [1280, 720], julia: None, samples: 1 }, &stop, &AtomicUsize::new(0)).unwrap();
            println!("log10 span {l}: {:.2}s skip {} unresolved {}", f.elapsed, f.skipped, f.unresolved);
        }
    }
    /// Benchmark set beyond the exactly repeating c = i: a non-symmetric Misiurewicz target at
    /// growing depth, a long-period minibrot, memory, and pixel agreement between precisions.
    #[test]
    #[ignore = "bench: cargo test --release bench_suite -- --ignored --nocapture"]
    fn bench_suite() {
        let stop = AtomicBool::new(false);
        let req = |cfg: Config, size: [usize; 2]| Request { sphere: None, exp_band: None, sieve: None, config: cfg, size, julia: None, samples: 1 };
        // 1. M(4,1) near −0.1011+0.9563i (|λ| ≈ 1.33: 8 iterations per decade, so deep frames are costly).
        for depth in [100usize, 300, 1000, 3000] {
            let t = std::time::Instant::now();
            let m = crate::discover::deep_misiurewicz(&["-0.1011".into(), "0.9563".into()], Some((4, 1)), depth + 40, &stop).unwrap();
            let find = t.elapsed().as_secs_f64();
            let mut cfg = Config { enabled: true, center: m.c.clone(), iterations: 2_000_000, ..Config::default() };
            cfg.set_log10_span(-(depth as f64));
            let t = std::time::Instant::now();
            let zref = reference_orbit_log(&cfg.center, cfg.log10_span(), cfg.iterations, &stop).unwrap();
            let orbit = t.elapsed().as_secs_f64();
            let f = render(req(cfg, [640, 360]), &stop, &AtomicUsize::new(0)).unwrap();
            println!("M(4,1) 1e-{depth}: find {find:.2}s, reference {orbit:.2}s ({} pts, {:.1} MB), frame {:.2}s, skip {}, unresolved {}, iterations {:?}",
                zref.len(), zref.len() as f64 * 16. / 1e6, f.elapsed, f.skipped, f.unresolved, f.escaped_iterations);
        }
        // 2. Long-period minibrot: nucleus search near the seahorse valley.
        let t = std::time::Instant::now();
        if let Ok((c, p, size)) = crate::discover::deep_nucleus(&["-0.743643887037151".into(), "0.131825904205330".into()], 1e-12, 20_000, &stop) {
            let mut cfg = Config { enabled: true, center: c, iterations: (p * 40).min(2_000_000), ..Config::default() };
            cfg.set_log10_span((size * 4.).log10());
            let f = render(req(cfg, [640, 360]), &stop, &AtomicUsize::new(0)).unwrap();
            println!("minibrot period {p}, size {size:.2e}: search {:.2}s, frame {:.2}s, unresolved {}", t.elapsed().as_secs_f64() - f.elapsed, f.elapsed, f.unresolved);
        }
        // 3. Accuracy: perturbation vs double-double where both are valid.
        let base = Config { enabled: true, center: ["-0.743643887037151".into(), "0.131825904205330".into()], span: 1e-13, iterations: 20_000, ..Config::default() };
        let a = render(req(Config { precision: Precision::Perturbation, ..base.clone() }, [320, 180]), &stop, &AtomicUsize::new(0)).unwrap();
        let b = render(req(Config { precision: Precision::DoubleDouble, ..base }, [320, 180]), &stop, &AtomicUsize::new(0)).unwrap();
        let same = a.image.pixels.iter().zip(&b.image.pixels).filter(|(x, y)| x == y).count();
        println!("accuracy 1e-13: {:.2}% identical pixels (perturbation {:.2}s vs double-double {:.2}s)", 100. * same as f64 / a.image.pixels.len() as f64, a.elapsed, b.elapsed);
        // 4. Memory of retained fields.
        println!("field memory at 1920x1080x1: {:.0} MB", (1920 * 1080 * std::mem::size_of::<Sample>()) as f64 / 1e6);
    }
    /// GPU frames agree with the CPU (skipped when no adapter is available).
    #[test]
    #[ignore = "needs a GPU: cargo test --release gpu_matches_cpu -- --ignored --nocapture"]
    fn gpu_matches_cpu() {
        let Some(name) = crate::gpu::adapter() else {
            println!("no GPU adapter");
            return;
        };
        let stop = AtomicBool::new(false);
        for (center, span, it) in [(["-0.75", "0.1"], 0.4, 2000), (["-0.743643887037151", "0.131825904205330"], 1e-9, 20_000), (["-0.743643887037151", "0.131825904205330"], 1e-20, 50_000)] {
            let base = Config { enabled: true, center: [center[0].into(), center[1].into()], span, iterations: it, relief: 0.4, ..Config::default() };
            let req = |gpu: bool| Request { sphere: None, exp_band: None, sieve: None, config: Config { gpu, ..base.clone() }, size: [960, 540], julia: None, samples: 1 };
            let cpu = render(req(false), &stop, &AtomicUsize::new(0)).unwrap();
            let gpu = render(req(true), &stop, &AtomicUsize::new(0)).unwrap();
            let (fc, fg) = (cpu.field.unwrap(), gpu.field.unwrap());
            let agree = fc.data.iter().zip(&fg.data).filter(|(a, b)| (a.value.is_nan() && b.value.is_nan()) || (a.value - b.value).abs() < 1.).count();
            let pct = 100. * agree as f64 / fc.data.len() as f64;
            println!("{name}: span {span:e}: CPU {:.3}s, GPU {:.3}s, {pct:.2}% samples within one iteration", cpu.elapsed, gpu.elapsed);
            // f32 deltas accumulate ~1e-7 relative error per iteration, so chaotic boundary
            // samples drift (RTX 2060: 99.4% at span 0.4, 95.8% at 1e-9 with 20k iterations).
            // A double-single (f32 pair) shader measured the same 95.7% at the same speed on
            // that driver, so it was not kept.
            // The GPU path is preview quality; this guards against real breakage.
            assert!(pct > 94., "GPU disagrees with CPU at span {span}");
        }
    }
    #[test]
    fn dense_panel_renders_ray_marched_scenes_with_supersampling() {
        let stop = AtomicBool::new(false);
        let scene = crate::raymarch::Scene { max_steps: 100, ..Default::default() };
        let cfg = Config { enabled: true, raymarch: Some(scene), ..Config::default() };
        let req = |s: usize| Request { sphere: None, exp_band: None, sieve: None, config: cfg.clone(), size: [40, 24], julia: None, samples: s };
        for s in [1, 2] {
            let f = render(req(s), &stop, &AtomicUsize::new(0)).unwrap();
            assert_eq!(f.image.size, [40, 24]);
            assert!(f.image.pixels.iter().any(|&p| p != f.image.pixels[0]));
        }
        let mut bad = cfg.clone();
        bad.raymarch.as_mut().unwrap().iterations = 0;
        assert!(bad.validate().is_err());
        // Survives a JSON round trip (projects, timeline keys, MCP patches).
        let back: Config = serde_json::from_value(serde_json::to_value(&cfg).unwrap()).unwrap();
        assert_eq!(back, cfg);
    }
    #[test]
    fn bla_matches_plain_perturbation() {
        let stop = AtomicBool::new(false);
        let views: [([&str; 2], f64, usize); 4] = [
            (["-0.743643887037151", "0.131825904205330"], 1e-11, 30_000),
            (["-1.7548776662466927", "0"], 1e-9, 20_000),
            (["-0.10109636384562", "0.95628651080914"], 1e-12, 20_000),
            (["0.001643721971153", "-0.822467633298876"], 1e-10, 40_000),
        ];
        for (center, span, it) in views {
            let base = Config { enabled: true, center: [center[0].into(), center[1].into()], span, iterations: it, relief: 0.4, precision: Precision::Perturbation, ..Config::default() };
            let req = |bla: bool| Request { sphere: None, exp_band: None, sieve: None, config: Config { bla, ..base.clone() }, size: [160, 90], julia: None, samples: 1 };
            let plain = render(req(false), &stop, &AtomicUsize::new(0)).unwrap();
            let fast = render(req(true), &stop, &AtomicUsize::new(0)).unwrap();
            let (a, b) = (plain.field.unwrap(), fast.field.unwrap());
            let agree = a.data.iter().zip(&b.data).filter(|(x, y)| (x.value.is_nan() && y.value.is_nan()) || (x.value - y.value).abs() < 0.05).count();
            let pct = 100. * agree as f64 / a.data.len() as f64;
            assert!(pct > 99.5, "BLA agrees on only {pct:.2}% at {center:?} span {span}");
        }
    }
    /// Extended-range loop vs the f64 deep path (where both are valid), then a minibrot below
    /// 1e-300 rendered from two references (a 12-pixel shift) must agree on the overlap.
    #[test]
    #[ignore = "slow: cargo test --release deep_minibrot -- --ignored --nocapture"]
    fn deep_minibrot_below_f64_range() {
        let stop = AtomicBool::new(false);
        let m = crate::discover::deep_misiurewicz(&["-0.1011".into(), "0.9563".into()], Some((4, 1)), 1200, &stop).unwrap();
        let field = |cfg: &Config, size: [usize; 2]| {
            let f = render(Request { sphere: None, exp_band: None, sieve: None, config: cfg.clone(), size, julia: None, samples: 1 }, &stop, &AtomicUsize::new(0)).unwrap();
            (f.field.unwrap(), f.elapsed, f.unresolved)
        };
        // 1. Same frame through both deep paths.
        let mut cfg = Config { enabled: true, center: m.c.clone(), iterations: 60_000, precision: Precision::Perturbation, ..Config::default() };
        cfg.set_log10_span(-400.);
        let (a, ta, _) = field(&cfg, [160, 90]);
        FORCE_FX.store(true, Ordering::Relaxed);
        let (b, tb, _) = field(&cfg, [160, 90]);
        FORCE_FX.store(false, Ordering::Relaxed);
        let agree = a.data.iter().zip(&b.data).filter(|(x, y)| (x.value.is_nan() && y.value.is_nan()) || (x.value - y.value).abs() < 0.05).count();
        println!("1e-400 M(4,1): f64 deep path {ta:.2}s, extended path {tb:.2}s, {:.2}% agree", 100. * agree as f64 / a.data.len() as f64);
        assert!(agree as f64 > 0.995 * a.data.len() as f64);
        // 2. A minibrot below f64's range near the Misiurewicz point.
        let t = std::time::Instant::now();
        let (c, p, size_log10) = crate::discover::deep_nucleus_log(&m.c, 1e-300, 0, 40_000, &stop).expect("minibrot");
        println!("nucleus period {p}, size 1e{size_log10:.1}, found in {:.1}s", t.elapsed().as_secs_f64());
        assert!(size_log10 < -300., "minibrot not below f64's range");
        let mut cfg = Config { enabled: true, center: c.clone(), iterations: (p * 60).min(2_000_000), precision: Precision::Perturbation, ..Config::default() };
        let l = size_log10 + 6f64.log10();
        cfg.set_log10_span(l);
        let (w, h) = (192, 108);
        // Ground truth: plain arbitrary-precision iteration of one pixel must give exactly the
        // extended loop's escape iteration, with and without the extended BLA table.
        {
            use crate::big::Big;
            let n = crate::big::limbs_for_log10(l - 10.);
            let half = 10f64.powf(l - l.floor()) * 0.5;
            let at = |s: &str, k: f64| Big::parse(s, n).unwrap().add(&Big::from_f64(k * half, n).mul_pow10(l.floor() as i64, n), n);
            let k = [-1., 0.5 * h as f64 / w as f64];
            let (cr, ci) = (at(&c[0], k[0]), at(&c[1], k[1]));
            let (mut zr, mut zi) = (Big::zero(), Big::zero());
            let mut esc = None;
            for it in 0..cfg.iterations {
                if zr.to_f64().powi(2) + zi.to_f64().powi(2) > 4. {
                    esc = Some(it);
                    break;
                }
                let sq = zr.add(&zi, n).mul(&zr.sub(&zi, n), n);
                let ri = zr.mul(&zi, n);
                zr = sq.add(&cr, n);
                zi = ri.add(&ri, n).add(&ci, n);
            }
            let (zref, tiny) = reference_orbit_ext(&cfg.center, cfg.log10_span(), cfg.iterations, &stop).unwrap();
            assert!(!tiny.is_empty(), "reference should pass below f64's range");
            let l2 = cfg.log10_span() * std::f64::consts::LOG2_10;
            let (se, sf) = (l2.floor() as i64, 2f64.powf(l2 - l2.floor()));
            let table = BlaFx::build(&zref, &tiny, l2, &stop).unwrap();
            let pe = (l2 - (w as f64).log2()).round() as i64;
            let dc = [k[0] * 0.5 * sf, k[1] * 0.5 * sf];
            for no_bla in [true, false] {
                NO_FX_BLA.store(no_bla, Ordering::Relaxed);
                let r = perturb_fx(dc, se, pe, &table, &zref, cfg.iterations, false, &stop, None).unwrap();
                NO_FX_BLA.store(false, Ordering::Relaxed);
                println!("brute force escapes at {esc:?}; extended loop (BLA {}) at {}", !no_bla, r.0);
                assert_eq!(Some(r.0), esc);
            }
        }
        let (f1, t1, u1) = field(&cfg, [w, h]);
        // Shift the centre by 12 pixels: a different reference orbit for the same picture.
        let mut shifted = cfg.clone();
        shifted.shift(12. / w as f64, 0.).unwrap();
        let (f2, t2, _) = field(&shifted, [w, h]);
        let (mut same, mut total) = (0, 0);
        for y in 0..h {
            for x in 0..w - 12 {
                let (p1, p2) = (f1.data[y * w + x + 12], f2.data[y * w + x]);
                total += 1;
                if p1.value.is_nan() == p2.value.is_nan() && (p1.value.is_nan() || (p1.value - p2.value).abs() < 0.5) {
                    same += 1;
                }
            }
        }
        let pct = 100. * same as f64 / total as f64;
        println!("minibrot at 1e{l:.0}: {t1:.2}s / {t2:.2}s, {:.1}% interior, two references agree on {pct:.2}%", 100. * u1 as f64 / (w * h) as f64);
        assert!(u1 > w * h / 50 && u1 < w * h * 95 / 100, "expected a visible minibrot, {u1} unresolved");
        assert!(pct > 98., "references disagree: {pct:.2}%");
    }
    #[test]
    #[ignore = "bench: cargo test --release bench_formula_bla -- --ignored --nocapture"]
    fn bench_formula_bla() {
        let stop = AtomicBool::new(false);
        let m = crate::discover::deep_misiurewicz(&["-0.1011".into(), "0.9563".into()], Some((4, 1)), 340, &stop).unwrap();
        for (f, l) in [("z^2 + c", -100.), ("z^2 + c", -295.), ("z^2 + c + (cos(z)^2 + sin(z)^2 - 1)", -100.)] {
            let mut cfg = Config { enabled: true, center: m.c.clone(), iterations: 60_000, formula: f.into(), ..Config::default() };
            cfg.set_log10_span(l);
            let req = |bla: bool| Request { sphere: None, exp_band: None, sieve: None, config: Config { bla, ..cfg.clone() }, size: [320, 180], julia: None, samples: 1 };
            let a = render(req(false), &stop, &AtomicUsize::new(0)).unwrap();
            let b = render(req(true), &stop, &AtomicUsize::new(0)).unwrap();
            let (fa, fb) = (a.field.unwrap(), b.field.unwrap());
            let same = fa.data.iter().zip(&fb.data).filter(|(x, y)| (x.value.is_nan() && y.value.is_nan()) || (x.value - y.value).abs() < 0.05).count();
            println!("{f} at 1e{l}: plain {:.2}s, BLA {:.2}s ({:.1}x), {:.2}% identical", a.elapsed, b.elapsed, a.elapsed / b.elapsed, 100. * same as f64 / fa.data.len() as f64);
        }
    }
    #[test]
    #[ignore = "bench: cargo test --release bench_bla -- --ignored --nocapture"]
    fn bench_bla() {
        let stop = AtomicBool::new(false);
        let m = crate::discover::deep_misiurewicz(&["-0.1011".into(), "0.9563".into()], Some((4, 1)), 1040, &stop).unwrap();
        for (name, center, l, it) in [
            ("seahorse 1e-13", ["-0.743643887037151".to_string(), "0.131825904205330".to_string()], -13., 50_000usize),
            ("M(4,1) 1e-300", m.c.clone(), -300., 200_000),
            ("M(4,1) 1e-1000", m.c.clone(), -1000., 200_000),
        ] {
            let mut cfg = Config { enabled: true, center, iterations: it, precision: Precision::Perturbation, ..Config::default() };
            cfg.set_log10_span(l);
            let req = |bla: bool| Request { sphere: None, exp_band: None, sieve: None, config: Config { bla, ..cfg.clone() }, size: [640, 360], julia: None, samples: 1 };
            let a = render(req(false), &stop, &AtomicUsize::new(0)).unwrap();
            let b = render(req(true), &stop, &AtomicUsize::new(0)).unwrap();
            let (fa, fb) = (a.field.unwrap(), b.field.unwrap());
            let agree = fa.data.iter().zip(&fb.data).filter(|(x, y)| (x.value.is_nan() && y.value.is_nan()) || (x.value - y.value).abs() < 0.05).count();
            println!("{name}: plain {:.2}s, BLA {:.2}s ({:.1}x), {:.2}% agree", a.elapsed, b.elapsed, a.elapsed / b.elapsed, 100. * agree as f64 / fa.data.len() as f64);
        }
    }
    #[test]
    fn custom_gradient_interpolates_and_wraps() {
        let s = vec![Stop { at: 0.5, rgb: [0, 0, 255] }, Stop { at: 0.0, rgb: [255, 0, 0] }];
        assert_eq!(gradient_colour(&s, 0.0), Color32::from_rgb(255, 0, 0));
        assert_eq!(gradient_colour(&s, 0.5), Color32::from_rgb(0, 0, 255));
        assert_eq!(gradient_colour(&s, 1.0), Color32::from_rgb(255, 0, 0));
        // Halfway segments mix both ways, including the wrap from 0.5 back to 1.0 ≡ 0.
        let (a, b) = (gradient_colour(&s, 0.25), gradient_colour(&s, 0.75));
        assert_eq!(a, b);
        assert!(a.r() > 100 && a.b() > 100 && a.g() == 0, "{a:?}");
        // A Custom-palette frame recolours from its field like any other palette.
        let stop = AtomicBool::new(false);
        let cfg = Config { enabled: true, center: ["-0.75".into(), "0.1".into()], span: 0.3, iterations: 400, ..Config::default() };
        let req = |c: Config| Request { sphere: None, exp_band: None, sieve: None, config: c, size: [40, 25], julia: None, samples: 1 };
        let base = render(req(cfg.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        let custom = Config { palette: Palette::Custom, gradient: default_gradient(), ..cfg.clone() };
        assert!(colour_only_change(&req(cfg), &req(custom.clone())));
        let fresh = render(req(custom.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        assert_eq!(colour_field(base.field.as_ref().unwrap(), &custom).pixels, fresh.image.pixels);
    }
    #[test]
    fn orbit_traps_colour_and_recolour_instantly() {
        let stop = AtomicBool::new(false);
        let base = Config { enabled: true, center: ["-0.75".into(), "0.1".into()], span: 0.3, iterations: 400, ..Config::default() };
        let req = |c: Config| Request { sphere: None, exp_band: None, sieve: None, config: c, size: [48, 30], julia: None, samples: 1 };
        let plain = render(req(base.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        let trapped_cfg = Config { trap: Some(Trap { shape: TrapShape::Cross, center: [0., 0.], radius: 0.5 }), ..base.clone() };
        let trapped = render(req(trapped_cfg.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        assert_ne!(plain.image.pixels, trapped.image.pixels);
        let f = trapped.field.unwrap();
        assert!(f.data.iter().filter(|s| !s.value.is_nan()).all(|s| s.trap.is_finite() && s.trap >= 0.));
        // Mix and scale are colouring: recolour exactly; moving the trap needs a new pass.
        let remix = Config { trap_mix: 0.3, trap_scale: 5., ..trapped_cfg.clone() };
        assert!(colour_only_change(&req(trapped_cfg.clone()), &req(remix.clone())));
        let fresh = render(req(remix.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        assert_eq!(colour_field(&f, &remix).pixels, fresh.image.pixels);
        let moved = Config { trap: Some(Trap { shape: TrapShape::Cross, center: [0.2, 0.], radius: 0.5 }), ..trapped_cfg.clone() };
        assert!(!colour_only_change(&req(trapped_cfg), &req(moved)));
        // Point trap distance of the orbit of c = 0 to the trap at 0 is exactly 0 after one step.
        let t = Trap { shape: TrapShape::Point, center: [0., 0.], radius: 0. };
        assert_eq!(trap_distance(&t, None, &mut vec![], &base, None, [0., 0.], 10), 0.);
    }
    #[test]
    fn raw_field_exports_as_pfm() {
        let stop = AtomicBool::new(false);
        let cfg = Config { enabled: true, center: ["-0.75".into(), "0.1".into()], span: 0.3, iterations: 300, relief: 0.3, ..Config::default() };
        let f = render(Request { sphere: None, exp_band: None, sieve: None, config: cfg.clone(), size: [20, 12], julia: None, samples: 2 }, &stop, &AtomicUsize::new(0)).unwrap();
        let dir = std::env::temp_dir().join(format!("pfm-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = export_field(f.field.as_ref().unwrap(), &cfg, &dir.join("raw")).unwrap();
        let bytes = std::fs::read(&p).unwrap();
        let header = b"PF
20 12
-1.0
";
        assert_eq!(&bytes[..header.len()], header);
        assert_eq!(bytes.len(), header.len() + 20 * 12 * 3 * 4);
        assert!(dir.join("raw.json").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn stripes_and_traps_work_below_the_f64_replay_range() {
        let stop = AtomicBool::new(false);
        let base = Config { enabled: true, center: ["-0.743643887037151".into(), "0.131825904205330".into()], iterations: 4000, precision: Precision::Auto, ..Config::default() };
        let req = |c: Config| Request { sphere: None, exp_band: None, sieve: None, config: c, size: [60, 40], julia: None, samples: 1 };
        // At 1e-11 both replays are valid: the perturbation replay must match the f64 one.
        let mut shallow = Config { span: 2e-11, layers: vec![Layer { source: LayerSource::Stripe, ..Layer::default() }], trap: Some(Trap { shape: TrapShape::Cross, center: [0., 0.], radius: 0.5 }), ..base.clone() };
        let a = render(req(shallow.clone()), &stop, &AtomicUsize::new(0)).unwrap().field.unwrap();
        shallow.span = 9e-13; // just below the f64 replay range: perturbation replay
        let b = render(req(shallow), &stop, &AtomicUsize::new(0)).unwrap().field.unwrap();
        assert!(a.data.iter().any(|s| !s.stripe.is_nan()) && b.data.iter().any(|s| !s.stripe.is_nan()));
        assert!(b.data.iter().any(|s| !s.trap.is_nan()), "trap missing below 1e-12");
        // Deep: 1e-40 with stripes has varied stripe values.
        let mut deep = Config { span: 1e-40, layers: vec![Layer { source: LayerSource::Stripe, ..Layer::default() }], ..base };
        deep.center = crate::discover::deep_misiurewicz(&["-0.1011".into(), "0.9563".into()], Some((4, 1)), 60, &stop).unwrap().c;
        let f = render(req(deep), &stop, &AtomicUsize::new(0)).unwrap().field.unwrap();
        let vals: Vec<f32> = f.data.iter().filter(|s| !s.stripe.is_nan()).map(|s| s.stripe).collect();
        assert!(!vals.is_empty());
        let (lo, hi) = vals.iter().fold((1f32, 0f32), |(l, h), v| (l.min(*v), h.max(*v)));
        // Deep pixels share a long orbit prefix, so stripe averages have low (but real) contrast;
        // the layer's scale amplifies it.
        assert!(hi - lo > 0.02, "deep stripes flat ({lo}..{hi})");
    }
    #[test]
    fn escape_angle_and_binary_decomposition_layers() {
        let stop = AtomicBool::new(false);
        let base = Config { enabled: true, center: ["-0.75".into(), "0.1".into()], span: 0.3, iterations: 400, ..Config::default() };
        let req = |c: Config| Request { sphere: None, exp_band: None, sieve: None, config: c, size: [50, 30], julia: None, samples: 1 };
        let plain = render(req(base.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        let field = plain.field.as_ref().unwrap();
        assert!(field.data.iter().filter(|s| !s.value.is_nan()).all(|s| s.angle.abs() <= std::f32::consts::PI + 1e-6));
        for src in [LayerSource::Angle, LayerSource::Binary] {
            let c = Config { layers: vec![Layer { source: src, blend: Blend::Normal, opacity: 1., scale: 1., palette: Palette::Grayscale, ..Layer::default() }], ..base.clone() };
            // Stored per sample: an instant recolour that matches a fresh render.
            assert!(colour_only_change(&req(base.clone()), &req(c.clone())));
            let fresh = render(req(c.clone()), &stop, &AtomicUsize::new(0)).unwrap();
            assert_eq!(colour_field(field, &c).pixels, fresh.image.pixels, "{src:?}");
            assert_ne!(fresh.image.pixels, plain.image.pixels, "{src:?} changed nothing");
        }
    }
    #[test]
    fn interior_coloured_by_detected_period() {
        let stop = AtomicBool::new(false);
        // The main cardioid (period 1) and the period-2 bulb, plus a period-3 minibrot region.
        for (center, span, expect) in [(["-0.1", "0.1"], 0.02, 1.), (["-1.0", "0.0"], 0.05, 2.), (["-1.7548776662466927", "0"], 1e-12, 3.)] {
            let cfg = Config { enabled: true, center: [center[0].into(), center[1].into()], span, iterations: 20_000, precision: Precision::Auto, ..Config::default() };
            let f = render(Request { sphere: None, exp_band: None, sieve: None, config: cfg, size: [24, 16], julia: None, samples: 1 }, &stop, &AtomicUsize::new(0)).unwrap();
            let periods: Vec<f32> = f.field.unwrap().data.iter().filter(|s| s.value.is_nan()).map(|s| s.period).collect();
            assert!(!periods.is_empty());
            let hits = periods.iter().filter(|&&p| p > 0. && (p as f64 / expect).fract() == 0.).count();
            assert!(hits as f64 > 0.9 * periods.len() as f64, "{center:?}: periods {:?}", &periods[..periods.len().min(12)]);
        }
    }
    #[test]
    fn final_panel_images_render_past_the_old_limit() {
        // The real export path (panel image) for a 6000×3375 dense frame goes through tiles.
        let mut v = crate::View::default();
        v.settings.source = crate::Source::Mandelbrot;
        v.detail.enabled = true;
        v.detail.iterations = 200;
        let img = crate::timeline::panel_image_logged(&v, [6000, 3375], &mut None, &AtomicBool::new(false), None).unwrap();
        assert_eq!(img.size, [6000, 3375]);
    }
    #[test]
    fn tiled_render_matches_a_single_render_and_exceeds_the_old_limit() {
        let stop = AtomicBool::new(false);
        for (center, l) in [(["-0.743643887037151", "0.131825904205330"], -6.), (["-0.75", "0.1"], -0.5)] {
            let mut cfg = Config { enabled: true, center: [center[0].into(), center[1].into()], iterations: 3000, ..Config::default() };
            cfg.set_log10_span(l);
            let req = Request { sphere: None, exp_band: None, sieve: None, config: cfg, size: [300, 200], julia: None, samples: 2 };
            let whole = render(req.clone(), &stop, &AtomicUsize::new(0)).unwrap().image;
            let tiled = render_tiled(req, 128, &stop, &AtomicUsize::new(0)).unwrap();
            let same = whole.pixels.iter().zip(&tiled.pixels).filter(|(a, b)| a == b).count();
            assert!(same as f64 > 0.99 * whole.pixels.len() as f64, "tiles differ: {same}/{}", whole.pixels.len());
        }
        // Deep (decades) frames tile too, and frames beyond 4096 px work.
        let mut deep = Config { enabled: true, center: ["0".into(), "1".into()], iterations: 2000, ..Config::default() };
        deep.set_log10_span(-320.);
        let big = Request { sphere: None, exp_band: None, sieve: None, config: Config { iterations: 200, ..Config::default() }, size: [5000, 100], julia: None, samples: 1 };
        let img = render_tiled(big, 2048, &stop, &AtomicUsize::new(0)).unwrap();
        assert_eq!(img.size, [5000, 100]);
        let d = render_tiled(Request { sphere: None, exp_band: None, sieve: None, config: deep, size: [200, 120], julia: None, samples: 1 }, 64, &stop, &AtomicUsize::new(0)).unwrap();
        assert!(d.pixels.iter().any(|&p| p != d.pixels[0]));
        let hist = Request { sphere: None, exp_band: None, sieve: None, config: Config { histogram: true, ..Config::default() }, size: [5000, 100], julia: None, samples: 1 };
        assert!(render_tiled(hist, 2048, &stop, &AtomicUsize::new(0)).is_err());
    }
    #[test]
    fn no_false_interiors_when_delta_squared_underflows() {
        // Along a zoom from the full set to a 1e-277 minibrot past a seahorse Misiurewicz point,
        // the 1e-261 frame once showed a smooth blob of false interior pixels: δz² underflows to
        // 0 at this depth and the interior check took that as "periodic".
        let stop = AtomicBool::new(false);
        let m = crate::discover::deep_misiurewicz_near(&["-0.7436438870371".into(), "0.1318259042053".into()], None, 700, 0.01, &stop).unwrap();
        let found = crate::discover::find_minibrots_deep(&m.c, -139., 0.75, 24, 5000, 40, &stop, &AtomicUsize::new(0)).unwrap();
        let f = found.iter().filter(|f| f.size_log10.is_some_and(|s| (-282. ..-272.).contains(&s))).min_by_key(|f| f.period).unwrap();
        let mut start = Config { enabled: true, iterations: 2000, ..Config::default() };
        start.reset_full_view(4. / 3., false);
        start.target = f.exact.clone().unwrap();
        start.target_span = 10f64.powf(f.size_log10.unwrap() + 6f64.log10());
        let cfg = Plan { start, frames: 9000 }.sample(8500).unwrap();
        assert!((cfg.log10_span() + 261.).abs() < 1.);
        let req = Request { sphere: None, exp_band: None, sieve: None, config: cfg, size: [64, 48], julia: None, samples: 1 };
        let frame = render(req, &stop, &AtomicUsize::new(0)).unwrap();
        assert_eq!(frame.unresolved, 0, "pixels wrongly left unresolved / interior");
    }
    #[test]
    #[ignore]
    fn bottcher_preview_png() {
        let Some(d) = std::env::var_os("RM_DUMP") else { return };
        for (name, avg) in [("angle", Average::ExternalAngle), ("grid", Average::ExternalGrid)] {
            let c = Config { enabled: true, center: ["-0.6".into(), "0".into()], span: 3.4, iterations: 400, average: avg, layers: vec![Layer { source: LayerSource::Stripe, opacity: 1., palette: Palette::Spectrum, ..Layer::default() }], ..Config::default() };
            let req = Request { sphere: None, exp_band: None, sieve: None, config: c, size: [640, 480], julia: None, samples: 2 };
            let f = render(req, &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
            crate::bookmarks::save_png(&f.image, &std::path::PathBuf::from(&d).join(format!("bottcher-{name}.png"))).unwrap();
        }
    }
    #[test]
    fn external_angle_layer_matches_bottcher_angles() {
        let cfg = Config { average: Average::ExternalAngle, ..Config::default() };
        let mut stack = vec![];
        let at = |p: [f64; 2], stack: &mut Vec<num_complex::Complex64>| {
            // Escape iteration with a large radius, as the renderer's smooth colouring uses.
            let c = num_complex::Complex64::new(p[0], p[1]);
            let mut z = c * 0.;
            let mut n = 0;
            while n < 500 && z.norm_sqr() < 1e20 { z = z * z + c; n += 1; }
            stripe_average(None, stack, &cfg, None, p, n, n as f64)
        };
        let right = at([1.0, 0.0], &mut stack);
        assert!(right.min(1. - right) < 1e-6, "{right}");
        let left = at([-2.5, 0.0], &mut stack);
        assert!((left - 0.5).abs() < 1e-6, "{left}");
        let mid = at([-0.5, 1.2], &mut stack);
        let tool = crate::tools::external_angle(num_complex::Complex64::new(-0.5, 1.2)).unwrap().0;
        assert!((mid - tool).abs() < 1e-6, "{mid} vs {tool}");
    }
    #[test]
    fn triangle_and_curvature_averages() {
        let stop = AtomicBool::new(false);
        let base = Config { enabled: true, center: ["-0.745".into(), "0.11".into()], span: 0.02, iterations: 800, layers: vec![Layer { source: LayerSource::Stripe, ..Layer::default() }], ..Config::default() };
        let field = |a: Average| {
            let req = Request { sphere: None, exp_band: None, sieve: None, config: Config { average: a, ..base.clone() }, size: [48, 32], julia: None, samples: 1 };
            render(req, &stop, &AtomicUsize::new(0)).unwrap().field.unwrap().data.iter().filter(|s| !s.value.is_nan() && !s.stripe.is_nan()).map(|s| s.stripe).collect::<Vec<f32>>()
        };
        let (s, t, c) = (field(Average::Stripe), field(Average::Triangle), field(Average::Curvature));
        for (name, v) in [("tia", &t), ("curv", &c)] {
            assert!(v.len() > 100 && v.iter().all(|x| (0. ..=1.).contains(x)), "{name}");
            let (lo, hi) = v.iter().fold((1f32, 0f32), |(a, b), &x| (a.min(x), b.max(x)));
            assert!(hi - lo > 0.05, "{name} flat: {lo}..{hi}");
        }
        assert_ne!(s, t);
        assert_ne!(t, c);
    }
    #[test]
    fn stripe_average_layer_adds_texture() {
        let stop = AtomicBool::new(false);
        let base = Config { enabled: true, center: ["-0.745".into(), "0.11".into()], span: 0.02, iterations: 800, ..Config::default() };
        let req = |c: Config| Request { sphere: None, exp_band: None, sieve: None, config: c, size: [60, 40], julia: None, samples: 1 };
        let striped = Config { layers: vec![Layer { source: LayerSource::Stripe, blend: Blend::Normal, opacity: 1., scale: 1., palette: Palette::Grayscale, ..Layer::default() }], ..base.clone() };
        let a = render(req(base), &stop, &AtomicUsize::new(0)).unwrap();
        let b = render(req(striped), &stop, &AtomicUsize::new(0)).unwrap();
        assert_ne!(a.image.pixels, b.image.pixels);
        let f = b.field.unwrap();
        let vals: Vec<f32> = f.data.iter().filter(|s| !s.value.is_nan()).map(|s| s.stripe).collect();
        assert!(vals.iter().all(|v| (0. ..=1.).contains(v)), "stripe values out of range");
        let (lo, hi) = vals.iter().fold((1f32, 0f32), |(l, h), v| (l.min(*v), h.max(*v)));
        assert!(hi - lo > 0.2, "stripe average has no variation ({lo}..{hi})");
        // Turning stripes on needs a recalculation (the values are computed on demand).
        let plain = Config { enabled: true, ..Config::default() };
        let with = Config { layers: vec![Layer { source: LayerSource::Stripe, ..Layer::default() }], ..plain.clone() };
        assert!(!colour_only_change(&req(plain), &req(with)));
    }
    #[test]
    fn colour_layers_blend_and_recolour_instantly() {
        let stop = AtomicBool::new(false);
        let base = Config { enabled: true, center: ["-0.75".into(), "0.1".into()], span: 0.3, iterations: 400, edges: 0.2, ..Config::default() };
        let req = |c: Config| Request { sphere: None, exp_band: None, sieve: None, config: c, size: [40, 25], julia: None, samples: 1 };
        let plain = render(req(base.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        let mut layered = base.clone();
        layered.layers = vec![Layer::default(), Layer { source: LayerSource::Iteration, blend: Blend::Multiply, palette: Palette::Custom, ..Layer::default() }];
        assert!(colour_only_change(&req(base.clone()), &req(layered.clone())));
        let fresh = render(req(layered.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        assert_ne!(fresh.image.pixels, plain.image.pixels);
        assert_eq!(colour_field(plain.field.as_ref().unwrap(), &layered).pixels, fresh.image.pixels);
        // Disabled or zero-opacity layers change nothing.
        let mut off = layered.clone();
        off.layers[0].enabled = false;
        off.layers[1].opacity = 0.;
        assert_eq!(colour_field(plain.field.as_ref().unwrap(), &off).pixels, plain.image.pixels);
        for mode in [Blend::Normal, Blend::Multiply, Blend::Screen, Blend::Overlay, Blend::Add, Blend::Difference] {
            for (b, t) in [(0., 0.), (1., 1.), (0.25, 0.75)] {
                let v = blend_channel(b, t, mode);
                assert!((0. ..=1.).contains(&v), "{mode:?}");
            }
        }
    }
    #[test]
    fn adaptive_antialiasing_is_close_to_full_and_cheaper() {
        let stop = AtomicBool::new(false);
        for (center, span, it) in [(["-0.75", "0.1"], 0.3, 600), (["-0.743643887037151", "0.131825904205330"], 1e-6, 4000)] {
            let base = Config { enabled: true, center: [center[0].into(), center[1].into()], span, iterations: it, ..Config::default() };
            for s in [6, 8] {
                let req = |adaptive: bool| Request { sphere: None, exp_band: None, sieve: None, config: Config { adaptive_aa: adaptive, ..base.clone() }, size: [160, 90], julia: None, samples: s };
                let full = render(req(false), &stop, &AtomicUsize::new(0)).unwrap();
                let fast = render(req(true), &stop, &AtomicUsize::new(0)).unwrap();
                let diff: f64 = full.image.pixels.iter().zip(&fast.image.pixels).map(|(p, q)| (p.r() as f64 - q.r() as f64).abs() + (p.g() as f64 - q.g() as f64).abs() + (p.b() as f64 - q.b() as f64).abs()).sum::<f64>() / (3 * full.image.pixels.len()) as f64;
                println!("{s}x{s} at span {span:e}: full {:.3}s, adaptive {:.3}s ({:.1}x), mean channel difference {diff:.2}", full.elapsed, fast.elapsed, full.elapsed / fast.elapsed.max(1e-9));
                assert!(diff < 2.5, "adaptive AA differs too much: {diff:.2}");
            }
        }
    }
    #[test]
    fn periodicity_checking_keeps_results_and_saves_time() {
        let stop = AtomicBool::new(false);
        // Views with large interiors: the whole set, and a minibrot by perturbation.
        for (center, span, it, p) in [(["-0.5", "0"], 3.0, 200_000, Precision::Binary64), (["-1.7548776662466927", "0"], 0.04, 200_000, Precision::DoubleDouble), (["-1.7548776662466927", "0"], 1e-11, 200_000, Precision::Perturbation)] {
            let base = Config { enabled: true, center: [center[0].into(), center[1].into()], span, iterations: it, precision: p, ..Config::default() };
            let req = |on: bool| Request { sphere: None, exp_band: None, sieve: None, config: Config { periodicity: on, ..base.clone() }, size: [120, 68], julia: None, samples: 1 };
            let slow = render(req(false), &stop, &AtomicUsize::new(0)).unwrap();
            let fast = render(req(true), &stop, &AtomicUsize::new(0)).unwrap();
            println!("{center:?} span {span:e} {p:?}: without {:.3}s, with {:.3}s, unresolved {} vs {}", slow.elapsed, fast.elapsed, slow.unresolved, fast.unresolved);
            assert_eq!(slow.unresolved, fast.unresolved);
            assert_eq!(slow.image.pixels, fast.image.pixels);
        }
    }
    #[test]
    #[ignore]
    fn carnival_look_preview() {
        let stop = AtomicBool::new(false);
        let c = Config { enabled: true, center: ["-0.743643887037151".into(), "0.131825904205330".into()], span: 2e-4, iterations: 4000, palette: Palette::Carnival, palette_scale: 1. / 40., relative_colour: true, relief: 0.6, edges: 0.35, ..Config::default() };
        let f = render(Request { sphere: None, exp_band: None, sieve: None, config: c, size: [640, 360], julia: None, samples: 2 }, &stop, &AtomicUsize::new(0)).unwrap();
        let out = std::env::var("OUT").unwrap_or("carnival.png".into());
        image::save_buffer(out, f.image.as_raw(), 640, 360, image::ColorType::Rgba8).unwrap();
    }
    #[test]
    fn histogram_colouring_spreads_the_palette_and_recolours() {
        let stop = AtomicBool::new(false);
        let base = Config { enabled: true, center: ["-0.743643887037151".into(), "0.131825904205330".into()], span: 1e-5, iterations: 3000, palette: Palette::Grayscale, ..Config::default() };
        let req = |c: Config| Request { sphere: None, exp_band: None, sieve: None, config: c, size: [80, 45], julia: None, samples: 1 };
        let plain = render(req(base.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        let eq = Config { histogram: true, ..base.clone() };
        assert!(colour_only_change(&req(base.clone()), &req(eq.clone())));
        let fresh = render(req(eq.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        assert_eq!(colour_field(plain.field.as_ref().unwrap(), &eq).pixels, fresh.image.pixels);
        // Equalised greyscale uses (nearly) the whole range of levels.
        let levels: std::collections::BTreeSet<u8> = fresh.image.pixels.iter().map(|p| p.r()).collect();
        assert!(levels.len() > 150, "only {} grey levels", levels.len());
    }
    #[test]
    fn custom_formulas_get_relief_and_edges_from_differentiation() {
        let stop = AtomicBool::new(false);
        let req = |c: Config| Request { sphere: None, exp_band: None, sieve: None, config: c, size: [80, 50], julia: None, samples: 1 };
        let base = Config { enabled: true, center: ["-0.5".into(), "-0.5".into()], span: 2.5, iterations: 300, precision: Precision::Binary64, formula: "abs(z)^2 + c".into(), ..Config::default() };
        let flat = render(req(base.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        let lit = render(req(Config { relief: 0.8, edges: 0.5, ..base.clone() }), &stop, &AtomicUsize::new(0)).unwrap();
        assert_ne!(flat.image.pixels, lit.image.pixels, "relief should change a custom-formula image");
        assert!(lit.field.unwrap().data.iter().any(|s| s.dir != [0.; 2] && s.de.is_finite()));
        // The custom z² + c derivative equals the built-in one: identical shading.
        let mb = Config { formula: String::new(), center: ["-0.75".into(), "0.1".into()], span: 0.3, relief: 0.6, edges: 0.4, ..base.clone() };
        let builtin = render(req(mb.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        let custom = render(req(Config { formula: "z^2 + c".into(), ..mb }), &stop, &AtomicUsize::new(0)).unwrap();
        let (a, b) = (builtin.field.unwrap(), custom.field.unwrap());
        let close = a.data.iter().zip(&b.data).filter(|(x, y)| x.dir == [0.; 2] && y.dir == [0.; 2] || (x.dir[0] - y.dir[0]).abs() < 1e-3 && (x.dir[1] - y.dir[1]).abs() < 1e-3).count();
        assert!(close as f64 > 0.97 * a.data.len() as f64, "slope directions agree on {close}/{}", a.data.len());
    }
    #[test]
    #[ignore = "bench: cargo test --release bench_gpu_formula -- --ignored --nocapture"]
    fn bench_gpu_formula() {
        let stop = AtomicBool::new(false);
        for (f, center, span) in [("abs(z)^2 + c", ["-1.762", "-0.028"], 0.05), ("z - (z^3 - 1)/(3z^2) + c", ["-0.45", "0"], 0.6), ("c*sin(z)", ["1.0", "0.3"], 1.5)] {
            let base = Config { enabled: true, formula: f.into(), center: [center[0].into(), center[1].into()], span, iterations: 5000, formula_converge: f.contains("3z^2"), formula_z0: if f.contains("3z^2") { [1., 0.] } else if f.contains("sin") { [std::f64::consts::FRAC_PI_2, 0.] } else { [0., 0.] }, formula_bailout: if f.contains("3z^2") { 1e6 } else { 50. }, ..Config::default() };
            let req = |gpu: bool| Request { sphere: None, exp_band: None, sieve: None, config: Config { gpu, ..base.clone() }, size: [1920, 1080], julia: None, samples: 1 };
            let a = render(req(false), &stop, &AtomicUsize::new(0)).unwrap();
            let b = render(req(true), &stop, &AtomicUsize::new(0)).unwrap();
            println!("{f}: CPU {:.2}s, GPU {:.2}s ({:.1}x)", a.elapsed, b.elapsed, a.elapsed / b.elapsed);
        }
    }
    /// Custom formulas compiled to WGSL agree with the CPU (skipped without an adapter).
    #[test]
    #[ignore = "needs a GPU: cargo test --release gpu_formulas -- --ignored --nocapture"]
    fn gpu_formulas_match_cpu() {
        let Some(name) = crate::gpu::adapter() else {
            println!("no GPU adapter");
            return;
        };
        let stop = AtomicBool::new(false);
        for p in crate::formula::PRESETS {
            let base = Config { enabled: true, formula: p.formula.into(), formula_z0: p.z0, formula_pixel_z: p.pixel_z, formula_converge: p.converge, formula_bailout: if p.converge { 1e6 } else { 2. }, center: [if p.pixel_z { "0" } else { "-0.4" }.into(), "0".into()], span: 3.5, iterations: 300, precision: Precision::Binary64, ..Config::default() };
            let req = |gpu: bool| Request { sphere: None, exp_band: None, sieve: None, config: Config { gpu, ..base.clone() }, size: [320, 200], julia: None, samples: 1 };
            let cpu = render(req(false), &stop, &AtomicUsize::new(0)).unwrap();
            let gpu = render(req(true), &stop, &AtomicUsize::new(0)).unwrap();
            let (a, b) = (cpu.field.unwrap(), gpu.field.unwrap());
            let agree = a.data.iter().zip(&b.data).filter(|(x, y)| (x.value.is_nan() && y.value.is_nan()) || (x.value - y.value).abs() < 1.).count();
            let pct = 100. * agree as f64 / a.data.len() as f64;
            println!("{name}: {:<20} CPU {:.3}s GPU {:.3}s, {pct:.1}% within one iteration", p.name, cpu.elapsed, gpu.elapsed);
            assert!(pct > 90., "{} disagrees: {pct:.1}%", p.name);
        }
    }
    #[test]
    fn custom_formulas_render_and_agree_with_the_builtin_recurrence() {
        let stop = AtomicBool::new(false);
        let req = |cfg: Config| Request { sphere: None, exp_band: None, sieve: None, config: cfg, size: [80, 50], julia: None, samples: 1 };
        let base = Config { enabled: true, center: ["-0.75".into(), "0.1".into()], span: 0.3, iterations: 400, precision: Precision::Binary64, ..Config::default() };
        let builtin = render(req(base.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        let custom = render(req(Config { formula: "z^2 + c".into(), ..base.clone() }), &stop, &AtomicUsize::new(0)).unwrap();
        assert_eq!(custom.unresolved, builtin.unresolved);
        assert_eq!(custom.escaped_iterations, builtin.escaped_iterations);
        for p in crate::formula::PRESETS {
            let f = p.formula;
            let cfg = Config { formula: f.into(), formula_z0: p.z0, formula_pixel_z: p.pixel_z, formula_converge: p.converge, center: ["-0.4".into(), "0".into()], span: 3.5, ..base.clone() };
            let frame = render(req(cfg), &stop, &AtomicUsize::new(0)).unwrap_or_else(|e| panic!("{f}: {e}"));
            let first = frame.image.pixels[0];
            assert!(frame.image.pixels.iter().any(|&p| p != first), "{f} rendered a uniform image");
        }
        // Arithmetic formulas continue in double-double past f64; transcendental ones stop.
        // z² + c at 1e-20 by double-double formula vs the built-in perturbation renderer.
        let m = crate::discover::deep_misiurewicz(&["-0.1011".into(), "0.9563".into()], Some((4, 1)), 40, &stop).unwrap();
        let deep = Config { center: m.c.clone(), span: 1e-20, iterations: 20_000, precision: Precision::Auto, ..base.clone() };
        let builtin = render(req(deep.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        let custom = render(req(Config { formula: "z^2 + c".into(), ..deep.clone() }), &stop, &AtomicUsize::new(0)).unwrap();
        let first = custom.image.pixels[0];
        assert!(custom.image.pixels.iter().any(|&p| p != first), "double-double formula frame is flat");
        let (fa, fb) = (builtin.field.unwrap(), custom.field.unwrap());
        // The two paths smooth differently (constant offset); compare around the mean offset.
        let diffs: Vec<f64> = fa.data.iter().zip(&fb.data).filter(|(a, b)| !a.value.is_nan() && !b.value.is_nan()).map(|(a, b)| a.value - b.value).collect();
        let mean = diffs.iter().sum::<f64>() / diffs.len().max(1) as f64;
        let agree = diffs.iter().filter(|d| (*d - mean).abs() < 0.5).count();
        assert_eq!(builtin.unresolved, custom.unresolved);
        assert!(agree as f64 > 0.97 * fa.data.len() as f64, "double-double formula agrees on {agree}/{}", fa.data.len());
        // Transcendental formulas deep-zoom by perturbation; with it off they stop at f64.
        let trig = Config { formula: "c*sin(z)".into(), span: 1e-14, formula_perturbation: false, ..base.clone() };
        assert!(render(req(trig), &stop, &AtomicUsize::new(0)).is_err());
        // Newton plane and root basins by perturbation vs double-double at 1e-22.
        // A basin-boundary point by double-double bisection between two different roots.
        let prog = crate::formula::Program::parse("z - (z^3 - 1)/(3z^2)").unwrap();
        let root_of = |z: crate::formula::Cd| {
            let (_, _, s, w) = crate::formula::iterate_dd(&prog, z, crate::formula::Cd::new(Dd::from(0.), Dd::from(0.)), 200, 1e10, 1e-40, &mut vec![]);
            assert_eq!(s, crate::formula::State::Converged);
            (w.arg() * 3. / std::f64::consts::TAU).round() as i64
        };
        let (mut a, mut b) = ((Dd::from(0.6), Dd::from(0.3)), (Dd::from(-0.3), Dd::from(0.6)));
        let ra = root_of(crate::formula::Cd::new(a.0, a.1));
        assert_ne!(ra, root_of(crate::formula::Cd::new(b.0, b.1)));
        for _ in 0..90 {
            let mid = ((a.0 + b.0) * Dd::from(0.5), (a.1 + b.1) * Dd::from(0.5));
            if root_of(crate::formula::Cd::new(mid.0, mid.1)) == ra { a = mid } else { b = mid }
        }
        let newton_centre = [a.0.decimal(), a.1.decimal()];
        let newton = Config { formula: "z - (z^3 - 1)/(3z^2)".into(), formula_pixel_z: true, formula_converge: true, formula_bailout: 1e10, center: newton_centre.clone(), span: 1e-22, iterations: 300, ..deep.clone() };
        let np = render(req(newton.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        let nd = render(req(Config { formula_perturbation: false, ..newton }), &stop, &AtomicUsize::new(0)).unwrap();
        assert!(np.image.pixels.iter().any(|&p| p != np.image.pixels[0]), "Newton frame at the basin boundary is flat");
        let same = np.image.pixels.iter().zip(&nd.image.pixels).filter(|(a, b)| a == b).count();
        assert!(same as f64 > 0.95 * np.image.pixels.len() as f64, "Newton perturbation vs double-double: {same}/{}", np.image.pixels.len());
        // Julia panel by perturbation vs double-double at 1e-22.
        let jreq = |c: Config| Request { sphere: None, exp_band: None, sieve: None, config: c, size: [80, 50], julia: Some([0., 1.]), samples: 1 };
        // z = i lies on the Julia set of c = i (the dendrite) and is exactly representable.
        let jc = Config { formula: "z^2 + c".into(), center: ["0".into(), "1".into()], span: 1e-22, iterations: 3000, ..deep.clone() };
        let jp = render(jreq(jc.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        let jd = render(jreq(Config { formula_perturbation: false, ..jc }), &stop, &AtomicUsize::new(0)).unwrap();
        assert!(jp.image.pixels.iter().any(|&p| p != jp.image.pixels[0]), "Julia frame at z = i is flat");
        let same = jp.image.pixels.iter().zip(&jd.image.pixels).filter(|(a, b)| a == b).count();
        assert!(same as f64 > 0.95 * jp.image.pixels.len() as f64, "Julia perturbation vs double-double: {same}/{}", jp.image.pixels.len());
        // Without formula perturbation, arithmetic formulas stop at double-double's limit.
        let too_deep = Config { formula: "z^3 + c".into(), span: 1e-29, formula_perturbation: false, ..base.clone() };
        assert!(render(req(too_deep), &stop, &AtomicUsize::new(0)).is_err());
        // With it, a typed z² + c at 1e-100 matches the built-in deep renderer.
        let m = crate::discover::deep_misiurewicz(&["-0.1011".into(), "0.9563".into()], Some((4, 1)), 140, &stop).unwrap();
        let deep = Config { center: m.c.clone(), span: 1e-100, iterations: 20_000, precision: Precision::Auto, formula: String::new(), ..base.clone() };
        let builtin = render(req(deep.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        let custom = render(req(Config { formula: "z^2 + c".into(), ..deep.clone() }), &stop, &AtomicUsize::new(0)).unwrap();
        assert_eq!(builtin.unresolved, custom.unresolved);
        assert_eq!(builtin.escaped_iterations, custom.escaped_iterations, "escape ranges at 1e-100");
        let (fa, fb) = (builtin.field.unwrap(), custom.field.unwrap());
        let diffs: Vec<f64> = fa.data.iter().zip(&fb.data).filter(|(a, b)| !a.value.is_nan() && !b.value.is_nan()).map(|(a, b)| a.value - b.value).collect();
        let mean = diffs.iter().sum::<f64>() / diffs.len().max(1) as f64;
        let agree = diffs.iter().filter(|d| (*d - mean).abs() < 0.5).count();
        assert!(agree as f64 > 0.97 * fa.data.len() as f64, "formula perturbation at 1e-100 agrees on {agree}/{}", fa.data.len());
        // Down to 1e-295 (depth stored as decades): typed z² + c vs the built-in deep path.
        {
            let m2 = crate::discover::deep_misiurewicz(&["-0.1011".into(), "0.9563".into()], Some((4, 1)), 340, &stop).unwrap();
            let mut d = Config { center: m2.c.clone(), iterations: 40_000, precision: Precision::Auto, formula: String::new(), ..base.clone() };
            d.set_log10_span(-295.);
            assert!(d.deep());
            let b = render(req(d.clone()), &stop, &AtomicUsize::new(0)).unwrap();
            let c = render(req(Config { formula: "z^2 + c".into(), ..d }), &stop, &AtomicUsize::new(0)).unwrap();
            assert_eq!(b.unresolved, c.unresolved);
            assert_eq!(b.escaped_iterations, c.escaped_iterations, "escape ranges at 1e-295");
        }
        // Below f64's range (1e-600): typed z² + c and a sin/cos identity vs the built-in path.
        {
            let m3 = crate::discover::deep_misiurewicz(&["-0.1011".into(), "0.9563".into()], Some((4, 1)), 650, &stop).unwrap();
            let mut d = Config { center: m3.c.clone(), iterations: 40_000, precision: Precision::Auto, formula: String::new(), ..base.clone() };
            d.set_log10_span(-600.);
            let b = render(req(d.clone()), &stop, &AtomicUsize::new(0)).unwrap();
            // Non-holomorphic and hybrid forms that equal z² + c exercise the Jacobian path:
            // conj(conj(z)²), re/im recomposition, and a two-stage hybrid of identical stages.
            for f in ["z^2 + c", "z^2 + c + (cos(z)^2 + sin(z)^2 - 1)", "conj(conj(z)^2) + c", "re(z^2) + i*im(z^2) + c", "z^2 + c; z^2 + c", "abs(re(z))^2 - abs(im(z))^2 + 2i*re(z)*im(z) + c"] {
                let c = render(req(Config { formula: f.into(), ..d.clone() }), &stop, &AtomicUsize::new(0)).unwrap_or_else(|e| panic!("{f}: {e}"));
                assert_eq!(b.unresolved, c.unresolved, "{f}");
                assert_eq!(b.escaped_iterations, c.escaped_iterations, "{f}: escape ranges at 1e-600");
            }
        }
        // Real-axis centre below f64's range: abs of an exactly-zero imaginary component needs
        // the per-pixel extended continuation. The abs identity equals z² + c, so compare with
        // the built-in renderer at the real-axis Misiurewicz point.
        {
            let mut d = Config { center: ["-1.5436890126920763615708559718017479865252032976509".into(), "0".into()], iterations: 20_000, precision: Precision::Auto, formula: String::new(), ..base.clone() };
            d.set_log10_span(-320.);
            let b = render(req(d.clone()), &stop, &AtomicUsize::new(0)).unwrap();
            let c = render(req(Config { formula: "abs(re(z))^2 - abs(im(z))^2 + 2i*re(z)*im(z) + c".into(), ..d.clone() }), &stop, &AtomicUsize::new(0)).unwrap();
            assert_eq!(b.unresolved, c.unresolved);
            assert_eq!(b.escaped_iterations, c.escaped_iterations, "real-axis abs identity at 1e-320");
            // Burning Ship itself on the real axis now renders (it used to report an error).
            let bs = render(req(Config { formula: "abs(z)^2 + c".into(), ..d }), &stop, &AtomicUsize::new(0)).unwrap();
            assert!(bs.image.pixels.iter().any(|&p| p != bs.image.pixels[0]), "Burning Ship at 1e-320 on the real axis is flat");
        }
        // Transcendental delta rules at depth: identities equal to z² + c, rendered by formula
        // perturbation at 1e-100, must match the built-in deep renderer.
        for f in ["z^2 + c + (cos(z)^2 + sin(z)^2 - 1)", "z^2 + c + (exp(z)*exp(-z) - 1)", "z^2 + c + (cosh(z)^2 - sinh(z)^2 - 1)"] {
            let custom = render(req(Config { formula: f.into(), ..deep.clone() }), &stop, &AtomicUsize::new(0)).unwrap_or_else(|e| panic!("{f}: {e}"));
            assert_eq!(builtin.unresolved, custom.unresolved, "{f}");
            assert_eq!(builtin.escaped_iterations, custom.escaped_iterations, "{f}: escape ranges at 1e-100");
        }
        // Burning Ship (abs rule) by perturbation vs double-double at 1e-25, on the real-axis
        // Misiurewicz point shared with the Mandelbrot set (on both boundaries).
        let bs = Config { formula: "abs(z)^2 + c".into(), center: ["-1.543689012692076361570855971801747".into(), "0".into()], span: 1e-25, iterations: 5000, ..deep };
        let pert = render(req(bs.clone()), &stop, &AtomicUsize::new(0)).unwrap();
        let dd = render(req(Config { formula_perturbation: false, ..bs }), &stop, &AtomicUsize::new(0)).unwrap();
        assert!(pert.image.pixels.iter().any(|&p| p != pert.image.pixels[0]), "Burning Ship frame is flat");
        let same = pert.image.pixels.iter().zip(&dd.image.pixels).filter(|(a, b)| a == b).count();
        assert!(same as f64 > 0.95 * pert.image.pixels.len() as f64, "Burning Ship perturbation vs double-double: {same}/{}", pert.image.pixels.len());
    }
    #[test]
    fn retained_field_recolours_exactly_like_a_fresh_render() {
        let stop = AtomicBool::new(false);
        let base = Config { enabled: true, center: ["-0.7436438870".into(), "0.1318259042".into()], span: 2e-6, iterations: 3000, relief: 0.5, edges: 0.4, ..Config::default() };
        let req = |c: &Config| Request { sphere: None, exp_band: None, sieve: None, config: c.clone(), size: [64, 40], julia: None, samples: 2 };
        let a = render(req(&base), &stop, &AtomicUsize::new(0)).unwrap();
        let field = a.field.clone().expect("field retained");
        assert_eq!(colour_field(&field, &base).pixels, a.image.pixels);
        let mut b = base.clone();
        b.palette = Palette::Ocean;
        b.palette_offset = 0.3;
        b.light_angle = 2.;
        b.banded = true;
        assert!(colour_only_change(&req(&base), &req(&b)));
        let fresh = render(req(&b), &stop, &AtomicUsize::new(0)).unwrap();
        assert_eq!(colour_field(&field, &b).pixels, fresh.image.pixels);
        // Geometry changes and switching derivative tracking need a new calculation.
        let mut c = base.clone();
        c.iterations = 4000;
        assert!(!colour_only_change(&req(&base), &req(&c)));
        let mut d = base.clone();
        (d.relief, d.edges) = (0., 0.);
        assert!(!colour_only_change(&req(&base), &req(&d)));
        let mut e = base.clone();
        e.relative_colour = true;
        let relative = render(req(&e), &stop, &AtomicUsize::new(0)).unwrap();
        assert_eq!(colour_field(&field, &e).pixels, relative.image.pixels);
        assert_ne!(relative.image.pixels, a.image.pixels);
    }
    #[test]
    fn extended_range_matches_plain_perturbation_and_reaches_record_depths() {
        let stop = AtomicBool::new(false);
        // Same pixel through the extended-range skip and the plain loop, at a depth f64 handles.
        let center = ["-0.10109636384562".to_string(), "0.95628651080914".to_string()];
        let zref = reference_orbit_log(&center, -9., 4000, &stop).unwrap();
        let dc = [3.1e-10, -1.7e-10];
        let plain = perturb(dc, &zref, 4000, true, &stop, None).unwrap();
        let skip = deep_skip(&zref, 4000, (5e-10f64).log2(), &stop).unwrap();
        assert_eq!(skip.skip, 1);
        let e = -40i64;
        let deep = perturb_deep([dc[0] * 2f64.powi(40), dc[1] * 2f64.powi(40)], e, 0, &skip, &zref, 4000, true, &stop, None).unwrap();
        assert_eq!(plain.0, deep.0);
        assert!((plain.4[0] - deep.4[0]).abs() <= 1e-6 * plain.4[0].abs().max(1.));
        // c = i repeats exactly, so the reference costs nothing at any depth.
        let zr = reference_orbit_log(&["0".into(), "1".into()], -250_010., 10, &stop).unwrap();
        assert_eq!(zr.len(), 11);
        assert_eq!(zr[10], zr[8]);
        let mut cfg = Config { enabled: true, center: ["0".into(), "1".into()], iterations: 1_400_000, ..Config::default() };
        cfg.set_log10_span(-250_010.);
        assert!(cfg.deep() && (cfg.log10_span() + 250_010.).abs() < 1e-6);
        cfg.zoom(0.5, [0., 0.]).unwrap();
        assert_eq!(cfg.center[1], "1");
        for depth in [-250_010., -250_050.] {
            cfg.set_log10_span(depth);
            let frame = render(Request { sphere: None, exp_band: None, sieve: None, config: cfg.clone(), size: [48, 27], julia: None, samples: 1 }, &stop, &AtomicUsize::new(0)).unwrap();
            let first = frame.image.pixels[0];
            assert!(frame.image.pixels.iter().any(|&p| p != first), "uniform frame at log10 span {depth}");
            assert!(frame.unresolved < 48 * 27 / 2, "unresolved {} at {depth}", frame.unresolved);
        }
    }
    #[test]
    fn audit_unresolved_samples_at_deep_zoom() {
        let directory =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("exports/quality-audit");
        std::fs::create_dir_all(&directory).unwrap();
        let mut config = Config {
            center: [
                "-7.424107772652224701003933654785e-1".into(),
                "1.481984646422255504943226538505e-1".into(),
            ],
            span: 2.86218930272993e-11,
            iterations: 1200,
            ..Config::default()
        };
        let mut stats = Vec::new();
        for (name, iterations, samples, diagnostic) in [
            ("cap-1200", 1200, 1, false),
            ("cap-4800", 4800, 1, false),
            ("cap-4800-aa4", 4800, 4, false),
            ("unresolved-diagnostic", 1200, 1, true),
        ] {
            config.iterations = iterations;
            config.show_unresolved = diagnostic;
            let frame = render(
                request(&config, [96, 64], Source::Mandelbrot, [0.; 2], samples),
                &AtomicBool::new(false),
                &AtomicUsize::new(0),
            )
            .unwrap();
            save_frame(&frame, &directory.join(format!("{name}.png"))).unwrap();
            stats.push(serde_json::json!({"name":name,"iterations":iterations,"samples_per_pixel":samples*samples,"unresolved_samples":frame.unresolved,"total_samples":96*64*samples*samples}));
        }
        assert!(
            stats[1]["unresolved_samples"].as_u64().unwrap()
                <= stats[0]["unresolved_samples"].as_u64().unwrap()
        );
        std::fs::write(
            directory.join("unresolved-audit.json"),
            serde_json::to_string_pretty(&stats).unwrap(),
        )
        .unwrap();
        let req = request(
            &Config {
                center: ["1".into(), "0".into()],
                ..Config::default()
            },
            [1, 1],
            Source::Mandelbrot,
            [0.; 2],
            1,
        );
        let point = inspect_point(&req, 0.5, 0.5).unwrap();
        assert_eq!(point.iteration, 3);
        assert!(point.escaped);
        assert!(point.distance_estimate.unwrap() > 0.);
    }
    #[test]
    fn antialiasing_determinism_and_unresolved_diagnostics() {
        assert_eq!(srgb((linear(0) + linear(255)) * 0.5), 188);
        let mut config = Config {
            iterations: 64,
            workers: 1,
            ..Config::default()
        };
        let one = render(
            request(&config, [48, 32], Source::Mandelbrot, [0.; 2], 1),
            &AtomicBool::new(false),
            &AtomicUsize::new(0),
        )
        .unwrap();
        let aa = render(
            request(&config, [48, 32], Source::Mandelbrot, [0.; 2], 4),
            &AtomicBool::new(false),
            &AtomicUsize::new(0),
        )
        .unwrap();
        assert_ne!(one.image.pixels, aa.image.pixels);
        config.workers = 0;
        let threaded = render(
            request(&config, [48, 32], Source::Mandelbrot, [0.; 2], 4),
            &AtomicBool::new(false),
            &AtomicUsize::new(0),
        )
        .unwrap();
        assert_eq!(threaded.image.pixels, aa.image.pixels);
        assert_eq!(threaded.unresolved, aa.unresolved);
        let stop = AtomicBool::new(false);
        let original = escape(
            Dd::from(1.),
            Dd::from(0.),
            64,
            Precision::Binary64,
            None,
            &stop,
        )
        .unwrap();
        assert_eq!(original.0, 3);
        let (_, _, escaped, z, _) = orbit(
            Dd::from(1.),
            Dd::from(0.),
            64,
            Precision::Binary64,
            None,
            &stop,
            false,
        )
        .unwrap();
        assert!(escaped);
        assert!(stable_colour(original.0, original.1, z, [1., 0.]).0 > original.0);
        config.show_unresolved = true;
        let diag = render(
            request(&config, [48, 32], Source::Mandelbrot, [0.; 2], 1),
            &stop,
            &AtomicUsize::new(0),
        )
        .unwrap();
        assert_eq!(diag.unresolved, one.unresolved);
        for (a, b) in one.image.pixels.iter().zip(diag.image.pixels.iter()) {
            if *a == Color32::from_rgb(7, 8, 19) {
                assert_eq!(*b, Color32::from_rgb(245, 55, 170));
            } else {
                assert_eq!(a, b);
            }
        }
    }
    #[test]
    fn prerender_jobs_write_reproducible_frames() {
        let mut state = State::default();
        let c = Config {
            iterations: 128,
            flight_frames: 2,
            flight_auto_iterations: false,
            output_size: [32, 32],
            ..Default::default()
        };
        start_batch(&mut state, c, Source::Mandelbrot, [0.; 2], true).unwrap();
        let rx = state.batch_rx.take().unwrap();
        loop {
            let message = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            if let Some(path) = message.strip_prefix("DONE Complete: ") {
                let dir = std::path::Path::new(path);
                assert!(dir.join("frame-00001.png").exists());
                let r: Request =
                    serde_json::from_slice(&std::fs::read(dir.join("frame-00001.json")).unwrap())
                        .unwrap();
                assert_eq!(r.config.center, r.config.target);
                break;
            }
            assert!(!message.starts_with("DONE"), "{message}");
        }
        let mut view = crate::View::default();
        view.settings.source = Source::Lissajous;
        view.settings.resolution = 16;
        view.transform.axes = [2, 3, 8];
        view.detail.output_size = [32, 32];
        view.detail.flight_frames = 2;
        let data = crate::math::generate(&view.settings).unwrap();
        let mut surface = State::default();
        start_surface_batch(&mut surface, view, data).unwrap();
        let rx = surface.batch_rx.take().unwrap();
        loop {
            let message = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            if let Some(path) = message.strip_prefix("DONE Complete: ") {
                assert!(std::path::Path::new(path).join("frame-00001.json").exists());
                break;
            }
            assert!(!message.starts_with("DONE"), "{message}");
        }
    }
    #[test]
    fn export_detail_preview_and_precision_samples() {
        let path = crate::root().join("detail-validation");
        std::fs::create_dir_all(&path).unwrap();
        let mut c = Config::default();
        c.center = c.target.clone();
        c.span = 2e-6;
        c.iterations = 8000;
        let frame = render(
            request(&c, [560, 320], Source::Mandelbrot, [0.; 2], 1),
            &AtomicBool::new(false),
            &AtomicUsize::new(0),
        )
        .unwrap();
        save_frame(&frame, &path.join("dense-preview.png")).unwrap();
        c.span = 1e-18;
        c.iterations = 8000;
        c.precision = Precision::DoubleDouble;
        let req = request(&c, [32, 18], Source::Mandelbrot, [0.; 2], 1);
        let mut rows = vec![];
        for i in 0..24 {
            let x = (i * 7 % 32) as f64 + 0.5;
            let y = (i * 5 % 18) as f64 + 0.5;
            let p = req.coordinate(x, y).unwrap();
            let result = escape(
                p[0],
                p[1],
                c.iterations,
                Precision::DoubleDouble,
                None,
                &AtomicBool::new(false),
            )
            .unwrap();
            rows.push(serde_json::json!({"input":[[p[0].0,p[0].1],[p[1].0,p[1].1]],"n":result.0,"norm_squared":result.1,"escaped":result.2}));
        }
        std::fs::write(
            path.join("double-double-samples.json"),
            serde_json::to_vec_pretty(
                &serde_json::json!({"iterations":c.iterations,"span":c.span,"rows":rows}),
            )
            .unwrap(),
        )
        .unwrap();
        let epsilon = Dd::parse("2.0000000000000000000000001").unwrap();
        assert_eq!(
            escape(
                epsilon,
                Dd::from(0.),
                10,
                Precision::DoubleDouble,
                None,
                &AtomicBool::new(false)
            )
            .unwrap()
            .0,
            1
        );
    }
    #[test]
    fn shading_options_change_colour_but_never_escape_classification() {
        let base = Config { iterations: 200, ..Config::default() };
        let render_with = |relief: f64, edges: f64| {
            let c = Config { relief, edges, ..base.clone() };
            render(request(&c, [48, 32], Source::Mandelbrot, [0.; 2], 1), &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap()
        };
        let plain = render_with(0., 0.);
        let shaded = render_with(1., 1.);
        assert_eq!(plain.unresolved, shaded.unresolved, "shading is cosmetic");
        assert_ne!(plain.image.pixels, shaded.image.pixels);
        // The derivative matches the analytic dz/dc for c = 1: z = 0, 1, 2, 5; dz = 0, 1, 3, 13.
        let (n, _, escaped, _, der) = orbit(Dd::from(1.), Dd::from(0.), 64, Precision::Binary64, None, &AtomicBool::new(false), true).unwrap();
        assert!(escaped && n == 3);
        assert_eq!(der, [13., 0.]);
        // Rendering is identical however rows are distributed.
        let a = render(request(&base, [40, 30], Source::Mandelbrot, [0.; 2], 1), &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
        let one = Config { workers: 1, ..base.clone() };
        let b = render(request(&one, [40, 30], Source::Mandelbrot, [0.; 2], 1), &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
        assert_eq!(a.image.pixels, b.image.pixels);
    }
    #[test]
    fn perturbation_agrees_with_double_double_and_brute_force() {
        let stop = AtomicBool::new(false);
        // 1) Moderate depth: escape counts match double-double for (almost) every pixel.
        let c = Config { center: ["-0.743643887037151".into(), "0.131825904205330".into()], span: 1e-12, iterations: 3000, ..Config::default() };
        let zref = reference_orbit(&c.center, c.span, c.iterations, &stop).unwrap();
        let (cx, cy) = (Dd::parse(&c.center[0]).unwrap(), Dd::parse(&c.center[1]).unwrap());
        let (mut same, mut total) = (0, 0);
        for gy in 0..12 {
            for gx in 0..16 {
                let d = [(gx as f64 / 16. - 0.5) * c.span, (gy as f64 / 12. - 0.5) * c.span];
                let p = perturb(d, &zref, c.iterations, false, &stop, None).unwrap();
                let q = orbit(cx + Dd::from(d[0]), cy + Dd::from(d[1]), c.iterations, Precision::DoubleDouble, None, &stop, false).unwrap();
                total += 1;
                if p.0 == q.0 && p.2 == q.2 {
                    same += 1;
                }
            }
        }
        assert!(same * 100 >= total * 97, "{same}/{total} pixels agree");
        // 2) Far beyond double-double (span 1e-60): compare with direct arbitrary-precision iteration.
        use crate::big::{Big, limbs_for_span};
        let deep = ["-1.7499999999999999999999999999999999999999999999999999999999999998".to_string(), "0.0000000000000000000000000000000000000000000000000000000000000001".to_string()];
        let span = 1e-60;
        let n = limbs_for_span(span);
        let zref = reference_orbit(&deep, span, 2000, &stop).unwrap();
        for k in 0..6 {
            let d = [(k as f64 - 2.5) * span / 7., (k as f64 % 3. - 1.) * span / 5.];
            let p = perturb(d, &zref, 2000, false, &stop, None).unwrap();
            let (cr, ci) = (Big::parse(&deep[0], n).unwrap().add(&Big::from_f64(d[0], n), n), Big::parse(&deep[1], n).unwrap().add(&Big::from_f64(d[1], n), n));
            let (mut zr, mut zi) = (Big::zero(), Big::zero());
            let mut count = 2000;
            for it in 0..2000 {
                let (a, b) = (zr.to_f64(), zi.to_f64());
                if a * a + b * b > 4. {
                    count = it;
                    break;
                }
                // Two products: zr² − zi² = (zr + zi)(zr − zi).
                let sq = zr.add(&zi, n).mul(&zr.sub(&zi, n), n);
                let ri = zr.mul(&zi, n);
                zr = sq.add(&cr, n);
                zi = ri.add(&ri, n).add(&ci, n);
            }
            assert_eq!(p.0, count, "pixel {k}");
        }
        // 3) The renderer chooses perturbation automatically for deep Mandelbrot views.
        let r = request(&Config { span: 1e-30, center: deep.clone(), ..Config::default() }, [8, 8], Source::Mandelbrot, [0.; 2], 1);
        assert_eq!(r.precision(), Precision::Perturbation);
        assert!(render(r, &stop, &AtomicUsize::new(0)).is_ok());
    }
    #[test]
    #[ignore = "benchmark: cargo test --release bench_ -- --ignored --nocapture"]
    fn bench_series_deep() {
        for its in [50_000usize, 300_000] {
            for sa in [false, true] {
                let c = Config { center: ["-0.7436438870371591058386397122138448246045".into(), "0.131825904205312703047112725789068913934".into()], span: 6e-17, iterations: its, series_approximation: sa, ..Config::default() };
                let f = render(request(&c, [480, 270], Source::Mandelbrot, [0.; 2], 1), &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
                println!("BENCH {its} its, series {sa}: {:.2}s, skipped {}, unresolved {}/{}", f.elapsed, f.skipped, f.unresolved, 480 * 270);
            }
        }
    }
    #[test]
    #[ignore = "benchmark: cargo test --release bench_ -- --ignored --nocapture"]
    fn bench_precision_modes() {
        for (name, p) in [("double-double", Precision::DoubleDouble), ("perturbation", Precision::Perturbation)] {
            let c = Config { center: ["-0.743643887037151".into(), "0.131825904205330".into()], span: 1e-12, iterations: 4000, precision: p, ..Config::default() };
            let f = render(request(&c, [640, 360], Source::Mandelbrot, [0.; 2], 1), &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
            println!("BENCH {name}: {:.2}s", f.elapsed);
        }
    }
    #[test]
    fn series_approximation_matches_perturbation_and_skips_iterations() {
        let stop = AtomicBool::new(false);
        let center = ["-0.7436438870371588707780645434936425750476099631645".to_string(), "0.1318259042053122928210973548747672652629886004964".to_string()];
        let span = 2e-15;
        let limit = 60_000;
        let zref = reference_orbit(&center, span, limit, &stop).unwrap();
        let h = span / 2.;
        let probes = [[-h, -h], [h, -h], [-h, h], [h, h], [0., 0.]];
        let s = series_for(&zref, h * 2f64.sqrt(), limit, &probes, &stop);
        assert!(s.skip > 500, "deep frames should skip many iterations, got {}", s.skip);
        let (mut same, mut total) = (0, 0);
        for gy in 0..10 {
            for gx in 0..10 {
                let d = [(gx as f64 / 10. - 0.45) * span, (gy as f64 / 10. - 0.45) * span];
                let a = perturb(d, &zref, limit, false, &stop, None).unwrap();
                let b = perturb(d, &zref, limit, false, &stop, Some(&s)).unwrap();
                total += 1;
                if a.2 == b.2 && (a.0 as i64 - b.0 as i64).abs() <= 1 {
                    same += 1;
                }
            }
        }
        assert!(same * 100 >= total * 97, "{same}/{total} pixels agree with series on");
        // Turning the option off renders without skipping.
        let c = Config { center: center.clone(), span, iterations: 20_000, ..Config::default() };
        assert_eq!(render(request(&c, [8, 6], Source::Mandelbrot, [0.; 2], 1), &stop, &AtomicUsize::new(0)).unwrap().skipped, 0);
    }
    #[test]
    fn deep_pixel_coordinates_remain_distinct() {
        let c = Config {
            span: 1e-22,
            ..Default::default()
        };
        let r = request(&c, [1920, 1080], Source::Mandelbrot, [0.; 2], 1);
        let a = r.coordinate(900., 500.).unwrap()[0];
        let b = r.coordinate(901., 500.).unwrap()[0];
        assert_eq!(a.0, b.0);
        assert!((b - a).value() > 0.);
    }
    #[test]
    fn known_orbits_and_cancellation() {
        let flag = AtomicBool::new(false);
        for p in [Precision::Binary64, Precision::DoubleDouble] {
            assert!(
                !escape(Dd::from(0.), Dd::from(0.), 100, p, None, &flag)
                    .unwrap()
                    .2
            );
            let e = escape(Dd::from(1.), Dd::from(0.), 100, p, None, &flag).unwrap();
            assert_eq!(e.0, 3);
            assert!(e.2);
        }
        flag.store(true, Ordering::Relaxed);
        assert!(
            escape(
                Dd::from(-0.75),
                Dd::from(0.1),
                100,
                Precision::DoubleDouble,
                None,
                &flag
            )
            .is_none()
        );
    }
    #[test]
    fn flight_reaches_target_and_render_is_deterministic() {
        let c = Config::default();
        let plan = Plan {
            frames: 30,
            start: c.clone(),
        };
        let end = plan.sample(29).unwrap();
        for i in 0..30 {
            let frame = plan.sample(i).unwrap();
            for k in 0..2 {
                let offset = (Dd::parse(&frame.center[k]).unwrap()
                    - Dd::parse(&c.target[k]).unwrap())
                .value()
                .abs()
                    / frame.span;
                assert!(offset < 0.5, "zoom target drifted out of frame");
            }
        }
        assert!((end.span - c.target_span).abs() < 1e-20);
        for k in 0..2 {
            assert!(
                (Dd::parse(&end.center[k]).unwrap() - Dd::parse(&c.target[k]).unwrap())
                    .value()
                    .abs()
                    < 1e-28
            );
        }
        let r = request(
            &Config {
                iterations: 128,
                ..c
            },
            [32, 24],
            Source::Mandelbrot,
            [0.; 2],
            1,
        );
        let a = render(r.clone(), &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
        let b = render(r, &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
        assert_eq!(a.image.pixels, b.image.pixels);
        assert!(a.unresolved > 0);
    }
}
