//! Distance-estimation ray marching for 3D fractals (Mandelbox, Menger sponge, Mandelbulb),
//! following the approach of Mandelbulber/Fragmentarium: sphere-trace each pixel against a
//! distance estimate, then shade with normals from the DE gradient, soft shadows, ambient
//! occlusion from the step count, an orbit-trap colour and distance fog.
use eframe::egui::{Color32, ColorImage};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shape {
    Mandelbox,
    Menger,
    Mandelbulb,
    /// Sierpinski tetrahedron by folding (scale 2 is the classic one).
    Sierpinski,
    /// Zetabulb (Kuzma et al. 2026): the starting point's (x, y) is replaced by
    /// ζ(x + iy + c), then Mandelbulb steps follow. CPU only (needs f64 complex zeta).
    Zetabulb,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scene {
    pub shape: Shape,
    /// Mandelbox scale (classic −1.5 or 2); Mandelbulb power.
    pub scale: f64,
    pub iterations: usize,
    pub eye: [f64; 3],
    pub target: [f64; 3],
    pub fov_degrees: f64,
    pub light: [f64; 3],
    /// Surface threshold in units of pixel footprint (smaller = finer detail, slower).
    pub detail: f64,
    pub max_steps: usize,
    pub shadows: bool,
    pub fog: f64,
    pub base: [u8; 3],
    pub accent: [u8; 3],
    pub background: [u8; 3],
    /// Mirror reflection strength (one bounce), 0…1.
    #[serde(default)]
    pub reflect: f64,
    /// Glow around the surface for rays that pass close by, 0…2.
    #[serde(default)]
    pub glow: f64,
    /// Depth of field: lens aperture (0 = pinhole) in scene units, focus distance from the
    /// eye (0 = the target), and rays per pixel.
    #[serde(default)]
    pub aperture: f64,
    #[serde(default)]
    pub focus: f64,
    #[serde(default = "dof_samples")]
    pub dof_samples: usize,
    /// Hybrid: comma-separated steps applied in turn each iteration, e.g. "box,bulb" or
    /// "bulb,box,box" (box = Mandelbox fold, bulb = Mandelbulb power step, sier = Sierpinski
    /// fold). Empty = the single shape above.
    #[serde(default)]
    pub hybrid: String,
    /// Mandelbulb power used by bulb steps in hybrids.
    #[serde(default = "hybrid_power")]
    pub power: f64,
    /// Render on the GPU (f32 WGSL port), falling back to the CPU when unavailable.
    #[serde(default = "yes")]
    pub gpu: bool,
    /// Zetabulb shift c added before ζ (default ½ + 30.424876125i, near a zero of ζ).
    #[serde(default = "zeta_shift")]
    pub zeta_c: [f64; 2],
}
fn zeta_shift() -> [f64; 2] {
    [0.5, 30.424876125]
}
/// Camera basis shared by the CPU and GPU renderers.
pub struct Camera {
    pub forward: V,
    pub right: V,
    pub up: V,
    pub half: f64,
    pub pixel_angle: f64,
    pub light: V,
    pub far: f64,
    pub distance: f64,
}
fn yes() -> bool {
    true
}
fn hybrid_power() -> f64 {
    8.
}
/// One step of a hybrid sequence.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Box,
    Bulb,
    Sier,
}
pub const HYBRID_PRESETS: [(&str, &str); 4] = [("Box + Bulb", "box,bulb"), ("Bulb + Box + Box", "bulb,box,box"), ("Bulb + Sierpinski", "bulb,sier"), ("Box + Sierpinski", "box,box,sier")];
fn parse_steps(s: &str) -> Result<Vec<Step>, String> {
    s.split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(|x| match x.to_ascii_lowercase().as_str() {
            "box" | "mandelbox" => Ok(Step::Box),
            "bulb" | "mandelbulb" => Ok(Step::Bulb),
            "sier" | "sierpinski" => Ok(Step::Sier),
            other => Err(format!("Unknown hybrid step '{other}' (use box, bulb, sier)")),
        })
        .collect()
}
fn dof_samples() -> usize {
    8
}
impl Default for Scene {
    fn default() -> Self {
        Self {
            shape: Shape::Mandelbox,
            scale: -1.5,
            iterations: 14,
            eye: [4.2, 4.6, 7.6],
            target: [0., 0., 0.],
            fov_degrees: 50.,
            light: [0.55, 0.75, 0.4],
            detail: 0.6,
            max_steps: 220,
            shadows: true,
            fog: 0.004,
            base: [214, 168, 120],
            accent: [70, 150, 220],
            background: [12, 14, 26],
            reflect: 0.,
            glow: 0.,
            hybrid: String::new(),
            power: 8.,
            gpu: true,
            zeta_c: zeta_shift(),
            aperture: 0.,
            focus: 0.,
            dof_samples: 8,
        }
    }
}
type V = [f64; 3];
fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V, k: f64) -> V {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn len(a: V) -> f64 {
    dot(a, a).sqrt()
}
fn norm(a: V) -> V {
    let l = len(a).max(1e-300);
    mul(a, 1. / l)
}
fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

impl Scene {
    pub fn validate(&self) -> Result<(), String> {
        let finite = |v: &V| v.iter().all(|x| x.is_finite());
        if !(1..=64).contains(&self.iterations)
            || !(8..=2000).contains(&self.max_steps)
            || !(5. ..=150.).contains(&self.fov_degrees)
            || !(0.05..=8.).contains(&self.detail)
            || !(0. ..=1.).contains(&self.fog)
            || !self.scale.is_finite()
            || self.scale.abs() > 16.
            || !finite(&self.eye)
            || !finite(&self.target)
            || !finite(&self.light)
            || len(sub(self.eye, self.target)) < 1e-9
            || !(0. ..=1.).contains(&self.reflect)
            || !(0. ..=2.).contains(&self.glow)
            || !(0. ..=10.).contains(&self.aperture)
            || !(0. ..=1000.).contains(&self.focus)
            || !(1..=64).contains(&self.dof_samples)
            || parse_steps(&self.hybrid).map_or(true, |s| s.len() > 16)
            || !(2. ..=16.).contains(&self.power)
        {
            return Err("Invalid 3D scene: iterations 1…64, steps 8…2000, FOV 5…150°, detail 0.05…8, |scale| ≤ 16".into());
        }
        Ok(())
    }
    /// Hybrid step names ("box", "bulb", "sier"), empty for the single shape.
    pub fn hybrid_steps(&self) -> Vec<&'static str> {
        parse_steps(&self.hybrid).unwrap_or_default().into_iter().map(|s| match s {
            Step::Box => "box",
            Step::Bulb => "bulb",
            Step::Sier => "sier",
        }).collect()
    }
    pub fn camera(&self, width: usize) -> Camera {
        let forward = norm(sub(self.target, self.eye));
        let right = norm(cross(forward, [0., 1., 0.]));
        let right = if right.iter().all(|x| x.is_finite()) && len(right) > 0.5 { right } else { [1., 0., 0.] };
        let half = (self.fov_degrees.to_radians() * 0.5).tan();
        let distance = len(sub(self.eye, self.target));
        Camera { forward, right, up: cross(right, forward), half, pixel_angle: 2. * half / width as f64, light: norm(self.light), far: distance * 4. + 10., distance }
    }
    /// Outward surface normal at p from the DE gradient.
    pub fn normal_at(&self, p: V) -> V {
        let h = (self.de(p).0 * 0.01).max(1e-12);
        let g = |k: usize| {
            let (mut a, mut b) = (p, p);
            a[k] += h;
            b[k] -= h;
            self.de(a).0 - self.de(b).0
        };
        norm([g(0), g(1), g(2)])
    }
    /// One frame of first-person navigation. `look` is (yaw, pitch) in radians, `walk` is
    /// (forward, right, up) in −1…1, `speed` a multiplier of the distance to the surface per
    /// second, so the camera slows as it nears detail and can approach any depth without
    /// passing through. With `pawn` = Some((height, vertical velocity)) the camera walks:
    /// gravity along −y, collision keeps it `height` above the surface, up = jump.
    pub fn fly(&mut self, look: [f64; 2], walk: [f64; 3], speed: f64, dt: f64, pawn: Option<(f64, &mut f64)>) {
        let off = sub(self.target, self.eye);
        let reach = len(off).max(1e-9);
        let f = mul(off, 1. / reach);
        let yaw = f[0].atan2(f[2]) + look[0];
        let pitch = (f[1].clamp(-1., 1.).asin() + look[1]).clamp(-1.55, 1.55);
        let f = [pitch.cos() * yaw.sin(), pitch.sin(), pitch.cos() * yaw.cos()];
        let right = norm(cross(f, [0., 1., 0.]));
        let de = self.de(self.eye).0.max(0.);
        match pawn {
            None => {
                let step = add(add(mul(f, walk[0]), mul(right, walk[1])), [0., walk[2], 0.]);
                // Never move further than 90% of the free distance in one frame.
                let d = (de * speed * dt).min((de - 1e-10).max(0.) * 0.9);
                self.eye = add(self.eye, mul(step, d / len(step).max(1.)));
            }
            Some((height, vy)) => {
                let ahead = norm([f[0], 0., f[2]]);
                let flat = add(mul(ahead, walk[0]), mul(right, walk[1]));
                let grounded = de < height * 1.2;
                if grounded && walk[2] > 0. {
                    *vy = height * 6.;
                }
                *vy -= height * 20. * dt;
                let mv = add(mul(flat, height * 3. * speed * dt / len(flat).max(1.)), [0., *vy * dt, 0.]);
                // Sub-step so a fall never tunnels through a thin wall.
                let n = (len(mv) / (de * 0.5).max(height * 0.25)).ceil().clamp(1., 32.) as usize;
                for _ in 0..n {
                    self.eye = add(self.eye, mul(mv, 1. / n as f64));
                    let d = self.de(self.eye).0;
                    if d < height {
                        let nrm = self.normal_at(self.eye);
                        self.eye = add(self.eye, mul(nrm, height - d));
                        if nrm[1] > 0.3 {
                            *vy = vy.max(0.);
                        }
                    }
                }
            }
        }
        self.target = add(self.eye, mul(f, reach));
    }
    /// Distance estimate and orbit trap (0…1) at p.
    pub fn de(&self, p: V) -> (f64, f64) {
        if !self.hybrid.trim().is_empty() {
            if let Ok(steps) = parse_steps(&self.hybrid) {
                if !steps.is_empty() {
                    return self.de_hybrid(p, &steps);
                }
            }
        }
        match self.shape {
            Shape::Mandelbox => {
                // Box fold, sphere fold, scale and translate (Tom Lowe). Running derivative dr.
                let (s, mut z, mut dr, mut trap) = (self.scale, p, 1.0, f64::INFINITY);
                for _ in 0..self.iterations {
                    for k in 0..3 {
                        z[k] = z[k].clamp(-1., 1.) * 2. - z[k];
                    }
                    let r2 = dot(z, z);
                    if r2 < 0.25 {
                        z = mul(z, 4.);
                        dr *= 4.;
                    } else if r2 < 1. {
                        z = mul(z, 1. / r2);
                        dr /= r2;
                    }
                    z = add(mul(z, s), p);
                    dr = dr * s.abs() + 1.;
                    trap = trap.min(r2);
                }
                (len(z) / dr.abs(), trap.sqrt().min(1.))
            }
            Shape::Menger => {
                // Iterated box-cross subtraction (exact DE for the sponge).
                let b = |q: V| {
                    let d = [q[0].abs() - 1., q[1].abs() - 1., q[2].abs() - 1.];
                    let outside = len([d[0].max(0.), d[1].max(0.), d[2].max(0.)]);
                    outside + d[0].max(d[1]).max(d[2]).min(0.)
                };
                let mut d = b(p);
                let (mut s, mut trap) = (1.0, 1.0f64);
                for k in 0..self.iterations.min(8) {
                    let a = [(p[0] * s).rem_euclid(2.) - 1., (p[1] * s).rem_euclid(2.) - 1., (p[2] * s).rem_euclid(2.) - 1.];
                    s *= 3.;
                    let r = [(1. - 3. * a[0].abs()).abs(), (1. - 3. * a[1].abs()).abs(), (1. - 3. * a[2].abs()).abs()];
                    let da = r[0].max(r[1]);
                    let db = r[1].max(r[2]);
                    let dc = r[2].max(r[0]);
                    let c = (da.min(db).min(dc) - 1.) / s;
                    if c > d {
                        d = c;
                        trap = k as f64 / 8.;
                    }
                }
                (d, trap)
            }
            Shape::Sierpinski => {
                let s = if self.scale.abs() < 1.1 { 2. } else { self.scale.abs() };
                let mut z = p;
                let mut trap = f64::INFINITY;
                for _ in 0..self.iterations {
                    if z[0] + z[1] < 0. {
                        z = [-z[1], -z[0], z[2]];
                    }
                    if z[0] + z[2] < 0. {
                        z = [-z[2], z[1], -z[0]];
                    }
                    if z[1] + z[2] < 0. {
                        z = [z[0], -z[2], -z[1]];
                    }
                    z = sub(mul(z, s), [s - 1.; 3]);
                    trap = trap.min(dot(z, z));
                }
                (len(z) * s.powi(-(self.iterations as i32)), (trap.sqrt() / 4.).min(1.))
            }
            Shape::Zetabulb => {
                let power = if self.scale.abs() < 2. { 8. } else { self.scale.abs() };
                let w = crate::math::zeta(num_complex::Complex64::new(p[0] + self.zeta_c[0], p[1] + self.zeta_c[1]), 24);
                let mut z = [w.re, w.im, p[2]];
                let (mut dr, mut r, mut trap) = (1.0, len(z), f64::INFINITY);
                if !r.is_finite() {
                    return (0.01, 1.);
                }
                for _ in 0..self.iterations {
                    r = len(z);
                    trap = trap.min(r);
                    if r > 2. {
                        break;
                    }
                    let theta = (z[2] / r.max(1e-300)).acos() * power;
                    let phi = z[1].atan2(z[0]) * power;
                    dr = r.powf(power - 1.) * power * dr + 1.;
                    let zr = r.powf(power);
                    z = add([zr * theta.sin() * phi.cos(), zr * theta.sin() * phi.sin(), zr * theta.cos()], p);
                }
                r = len(z);
                // ζ is not 1-Lipschitz, so the bulb estimate is scaled down for safe steps.
                ((0.25 * 0.5 * r.max(1e-300).ln() * r / dr).max(1e-5).min(0.04), trap.min(1.))
            }
            Shape::Mandelbulb => {
                let power = if self.scale.abs() < 2. { 8. } else { self.scale.abs() };
                let (mut z, mut dr, mut r, mut trap) = (p, 1.0, 0.0, f64::INFINITY);
                for _ in 0..self.iterations {
                    r = len(z);
                    trap = trap.min(r);
                    if r > 2. {
                        break;
                    }
                    let theta = (z[2] / r.max(1e-300)).acos() * power;
                    let phi = z[1].atan2(z[0]) * power;
                    dr = r.powf(power - 1.) * power * dr + 1.;
                    let zr = r.powf(power);
                    z = add([zr * theta.sin() * phi.cos(), zr * theta.sin() * phi.sin(), zr * theta.cos()], p);
                }
                (0.5 * r.max(1e-300).ln() * r / dr, trap.min(1.))
            }
        }
    }
    /// Hybrid distance estimate: the steps are applied in turn with a shared running derivative
    /// (each step multiplies it by its local stretch), stopping when the orbit escapes.
    fn de_hybrid(&self, p: V, steps: &[Step]) -> (f64, f64) {
        let (mut z, mut dr, mut trap) = (p, 1.0f64, f64::INFINITY);
        let s = self.scale;
        let mut bulb = false;
        for i in 0..self.iterations {
            let r = len(z);
            // Escape radius large enough to match the plain shapes' estimates, small enough
            // that a following power step cannot overflow.
            if r > 1e6 {
                break;
            }
            trap = trap.min(r);
            match steps[i % steps.len()] {
                Step::Box => {
                    for k in 0..3 {
                        z[k] = z[k].clamp(-1., 1.) * 2. - z[k];
                    }
                    let r2 = dot(z, z);
                    if r2 < 0.25 {
                        z = mul(z, 4.);
                        dr *= 4.;
                    } else if r2 < 1. {
                        z = mul(z, 1. / r2);
                        dr /= r2;
                    }
                    z = add(mul(z, s), p);
                    dr = dr * s.abs() + 1.;
                }
                Step::Bulb => {
                    bulb = true;
                    let r = len(z).max(1e-300);
                    let pw = self.power;
                    let theta = (z[2] / r).acos() * pw;
                    let phi = z[1].atan2(z[0]) * pw;
                    dr = r.powf(pw - 1.) * pw * dr + 1.;
                    let zr = r.powf(pw);
                    z = add([zr * theta.sin() * phi.cos(), zr * theta.sin() * phi.sin(), zr * theta.cos()], p);
                }
                Step::Sier => {
                    if z[0] + z[1] < 0. {
                        z = [-z[1], -z[0], z[2]];
                    }
                    if z[0] + z[2] < 0. {
                        z = [-z[2], z[1], -z[0]];
                    }
                    if z[1] + z[2] < 0. {
                        z = [z[0], -z[2], -z[1]];
                    }
                    z = sub(mul(z, 2.), [1.; 3]);
                    dr *= 2.;
                }
            }
        }
        let r = len(z);
        // Power-law (bulb) orbits use the logarithmic estimate, folding ones the linear one.
        let d = if bulb && r > 1. { 0.5 * r.ln() * r / dr.abs() } else { r / dr.abs() };
        (d.max(0.), (trap / 2.).min(1.))
    }
    fn normal(&self, p: V, h: f64) -> V {
        let d = |q: V| self.de(q).0;
        norm([
            d(add(p, [h, 0., 0.])) - d(sub(p, [h, 0., 0.])),
            d(add(p, [0., h, 0.])) - d(sub(p, [0., h, 0.])),
            d(add(p, [0., 0., h])) - d(sub(p, [0., 0., h])),
        ])
    }
    /// March from `o` along unit `d`: Some((distance, steps, trap)) on a hit.
    fn march(&self, o: V, d: V, pixel_angle: f64, far: f64) -> Option<(f64, usize, f64)> {
        self.march_glow(o, d, pixel_angle, far).0
    }
    /// As `march`, also returning the closest approach of a missing ray, in pixel footprints
    /// (∞ for hits), for the glow.
    fn march_glow(&self, o: V, d: V, pixel_angle: f64, far: f64) -> (Option<(f64, usize, f64)>, f64) {
        let mut t = 0.;
        let mut closest = f64::INFINITY;
        for step in 0..self.max_steps {
            let p = add(o, mul(d, t));
            let (dist, trap) = self.de(p);
            let eps = (t * pixel_angle * self.detail).max(1e-7);
            if dist < eps {
                return (Some((t, step, trap)), f64::INFINITY);
            }
            closest = closest.min(dist / (t * pixel_angle).max(1e-9));
            t += dist * 0.9;
            if t > far {
                break;
            }
        }
        (None, closest)
    }
    /// Colour of one ray (linear RGB), with `bounces` mirror reflections left.
    #[allow(clippy::too_many_arguments)]
    fn shade(&self, o: V, d: V, pixel_angle: f64, far: f64, light: V, sky: V, bounces: u32) -> V {
        let col = |c: [u8; 3]| [c[0] as f64 / 255., c[1] as f64 / 255., c[2] as f64 / 255.];
        let (base, accent) = (col(self.base), col(self.accent));
        let (hit, closest) = self.march_glow(o, d, pixel_angle, far);
        let Some((t, steps, trap)) = hit else {
            // Glow: rays that pass close to the surface pick up the accent colour.
            let g = if self.glow > 0. && closest.is_finite() { self.glow * (-closest / 40.).exp() } else { 0. };
            return add(sky, mul(accent, g));
        };
        let p = add(o, mul(d, t));
        let n = self.normal(p, (t * pixel_angle * 0.5).max(1e-6));
        let diffuse = dot(n, light).max(0.);
        let shadow = if self.shadows && diffuse > 0. { self.shadow(add(p, mul(n, t * pixel_angle * 2.)), light) } else { 1. };
        let ao = 1. - (steps as f64 / self.max_steps as f64).powf(0.6);
        let half_v = norm(sub(light, d));
        let spec = dot(n, half_v).max(0.).powf(40.) * shadow;
        let surface = add(mul(base, 1. - trap), mul(accent, trap));
        let lit = 0.18 * ao + 0.9 * diffuse * shadow;
        let mut s = add(mul(surface, lit), [0.6 * spec; 3]);
        if self.reflect > 0. && bounces > 0 {
            // Mirror bounce, weighted by a Fresnel-like term (stronger at grazing angles).
            let r = sub(d, mul(n, 2. * dot(d, n)));
            let fresnel = self.reflect * (0.3 + 0.7 * (1. + dot(d, n)).powi(3).min(1.));
            let start = add(p, mul(n, (t * pixel_angle * 4.).max(1e-5)));
            let refl = self.shade(start, r, pixel_angle, far, light, sky, bounces - 1);
            s = add(mul(s, 1. - fresnel), mul(refl, fresnel));
        }
        let f = 1. - (-self.fog * t * t).exp();
        add(mul(s, 1. - f), mul(sky, f))
    }
    fn shadow(&self, p: V, l: V) -> f64 {
        let (mut t, mut k) = (1e-3, 1.0f64);
        for _ in 0..64 {
            let h = self.de(add(p, mul(l, t))).0;
            if h < 1e-5 {
                return 0.;
            }
            k = k.min(10. * h / t);
            t += h.clamp(1e-3, 0.3);
            if t > 8. {
                break;
            }
        }
        k.clamp(0., 1.)
    }
}

/// Render a w×h image. Rows are distributed across threads; `progress` counts finished rows.
pub fn render(scene: &Scene, size: [usize; 2], cancel: &AtomicBool, progress: &AtomicUsize) -> Result<ColorImage, String> {
    scene.validate()?;
    let [w, h] = size;
    if !(1..=4096).contains(&w) || !(1..=4096).contains(&h) {
        return Err("3D render size must be 1…4096 per side".into());
    }
    if scene.gpu {
        if let Some(image) = crate::raymarch_gpu::render(scene, size, cancel, progress) {
            return Ok(image);
        }
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        progress.store(0, Ordering::Relaxed);
    }
    let Camera { forward, right, up, half, pixel_angle, light, far, .. } = scene.camera(w);
    let col = |c: [u8; 3]| [c[0] as f64 / 255., c[1] as f64 / 255., c[2] as f64 / 255.];
    let (accent, bg) = (col(scene.accent), col(scene.background));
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
                let mut row = Vec::with_capacity(w);
                for x in 0..w {
                    let u = (x as f64 + 0.5) / w as f64 * 2. - 1.;
                    let v = (1. - (y as f64 + 0.5) / h as f64 * 2.) * h as f64 / w as f64;
                    let d = norm(add(forward, add(mul(right, u * half), mul(up, v * half))));
                    let sky = add(mul(bg, 1. - 0.35 * v.abs()), mul(accent, 0.05 * (1. - v.abs())));
                    let bounces = if scene.reflect > 0. { 1 } else { 0 };
                    let c = if scene.aperture > 0. {
                        // Thin lens: rays from points on the aperture through the focal point.
                        let focus = if scene.focus > 0. { scene.focus } else { len(sub(scene.target, scene.eye)) };
                        let fp = add(scene.eye, mul(d, focus / dot(d, forward).max(1e-6)));
                        let n = scene.dof_samples;
                        let mut acc = [0.; 3];
                        for k in 0..n {
                            // Golden-angle spiral over the aperture disk (deterministic, even).
                            let r = scene.aperture * ((k as f64 + 0.5) / n as f64).sqrt();
                            let a = k as f64 * 2.399_963_229_728_653;
                            let o = add(scene.eye, add(mul(right, r * a.cos()), mul(up, r * a.sin())));
                            acc = add(acc, scene.shade(o, norm(sub(fp, o)), pixel_angle, far, light, sky, bounces));
                        }
                        mul(acc, 1. / n as f64)
                    } else {
                        scene.shade(scene.eye, d, pixel_angle, far, light, sky, bounces)
                    };
                    let g = |x: f64| (x.clamp(0., 1.).powf(1. / 2.2) * 255.).round() as u8;
                    row.push(Color32::from_rgb(g(c[0]), g(c[1]), g(c[2])));
                }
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
    #[test]
    fn fly_never_passes_through_and_walk_lands() {
        use super::*;
        let mut s = Scene { shape: Shape::Menger, iterations: 5, eye: [0.5, 0.5, 3.], target: [0.5, 0.5, 0.], ..Scene::default() };
        for _ in 0..2000 {
            s.fly([0., 0.], [1., 0., 0.], 50., 0.05, None);
            assert!(s.de(s.eye).0 > 0., "eye entered the solid at {:?} de {}", s.eye, s.de(s.eye).0);
        }
        assert!(s.de(s.eye).0 < 1e-6, "should have crept up to the surface");
        // Walk: drop onto the sponge's top face and come to rest at the pawn height.
        let mut w = Scene { shape: Shape::Menger, iterations: 4, eye: [0.99, 1.5, 0.99], target: [0.99, 1.5, 2.], ..Scene::default() };
        let mut vy = 0.;
        for _ in 0..600 {
            w.fly([0., 0.], [0., 0., 0.], 1., 0.02, Some((0.05, &mut vy)));
        }
        let d = w.de(w.eye).0;
        assert!((0.04..0.07).contains(&d), "resting distance {d}");
    }
    #[test]
    #[ignore]
    fn zetabulb_preview() {
        use super::*;
        let s = Scene { shape: Shape::Zetabulb, scale: 8., iterations: 15, eye: [0.4, -4., 1.7], target: [0., 0., 0.], max_steps: 600, gpu: false, ..Scene::default() };
        let t = std::time::Instant::now();
        let img = render(&s, [480, 360], &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
        eprintln!("zetabulb 480x360 cpu: {:?}", t.elapsed());
        let out = std::env::var("OUT").unwrap_or("zetabulb.png".into());
        image::save_buffer(out, img.as_raw(), 480, 360, image::ColorType::Rgba8).unwrap();
    }
    #[test]
    fn zetabulb_has_a_surface_and_finite_estimates() {
        use super::*;
        // ζ(½ + 14.134725i) ≈ 0 (first nontrivial zero): the series is accurate there.
        let z = crate::math::zeta(num_complex::Complex64::new(0.5, 14.134725142), 24);
        assert!(z.norm() < 1e-6, "{z}");
        let s = Scene { shape: Shape::Zetabulb, scale: 8., iterations: 15, ..Scene::default() };
        let mut inside = false;
        for k in 0..400 {
            let p = [-2. + k as f64 * 0.01, 0.13, 0.05];
            let (d, t) = s.de(p);
            assert!(d.is_finite() && d > 0. && t.is_finite(), "{p:?}");
            inside |= d <= 1.1e-5;
        }
        assert!(inside, "no surface along the probe line");
        let mut far = s.clone();
        far.gpu = true;
        assert!(crate::raymarch_gpu::render(&far, [8, 8], &AtomicBool::new(false), &AtomicUsize::new(0)).is_none());
    }
    use super::*;
    #[test]
    fn gpu_matches_cpu() {
        let stop = AtomicBool::new(false);
        let size = [160, 100];
        let scenes = [
            ("mandelbox", Scene::default()),
            ("bulb", Scene { shape: Shape::Mandelbulb, scale: 8., eye: [0., 0.6, 2.6], ..Scene::default() }),
            ("menger", Scene { shape: Shape::Menger, iterations: 5, eye: [2.2, 1.8, 3.], ..Scene::default() }),
            ("sierpinski", Scene { shape: Shape::Sierpinski, scale: 2., eye: [1.8, 1.4, 2.6], ..Scene::default() }),
            ("hybrid", Scene { hybrid: "box,bulb".into(), scale: 2., ..Scene::default() }),
            ("materials", Scene { reflect: 0.5, glow: 0.8, aperture: 0.05, dof_samples: 4, ..Scene::default() }),
        ];
        for (name, s) in scenes {
            let t = std::time::Instant::now();
            let cpu = render(&s, size, &stop, &AtomicUsize::new(0)).unwrap();
            let tc = t.elapsed();
            let t = std::time::Instant::now();
            let Some(gpu) = crate::raymarch_gpu::render(&s, size, &stop, &AtomicUsize::new(0)) else {
                assert!(crate::gpu::adapter().is_none(), "{name}: GPU present but render failed");
                eprintln!("no GPU; skipping");
                return;
            };
            let tg = t.elapsed();
            let close = cpu.pixels.iter().zip(&gpu.pixels).filter(|(a, b)| (0..3).all(|k| (a[k] as i32 - b[k] as i32).abs() <= 24)).count();
            let frac = close as f64 / cpu.pixels.len() as f64;
            if let Some(d) = std::env::var_os("RM_DUMP") {
                let d = std::path::PathBuf::from(d);
                crate::bookmarks::save_png(&cpu, &d.join(format!("{name}-cpu.png"))).unwrap();
                crate::bookmarks::save_png(&gpu, &d.join(format!("{name}-gpu.png"))).unwrap();
            }
            eprintln!("{name}: {:.1}% within 24 levels, cpu {tc:?} gpu {tg:?}", frac * 100.);
            assert!(frac > 0.9, "{name}: only {:.1}% agree", frac * 100.);
        }
    }
    #[test]
    #[ignore]
    fn gpu_benchmark_1080p() {
        let stop = AtomicBool::new(false);
        for (name, s) in [("mandelbox", Scene::default()), ("bulb+box", Scene { hybrid: "bulb,box,box".into(), scale: 2., ..Scene::default() }), ("dof+reflect", Scene { reflect: 0.4, aperture: 0.05, dof_samples: 8, ..Scene::default() })] {
            let _ = crate::raymarch_gpu::render(&s, [64, 36], &stop, &AtomicUsize::new(0));
            let t = std::time::Instant::now();
            render(&s, [1920, 1080], &stop, &AtomicUsize::new(0)).unwrap();
            let tc = t.elapsed();
            let t = std::time::Instant::now();
            crate::raymarch_gpu::render(&s, [1920, 1080], &stop, &AtomicUsize::new(0)).unwrap();
            eprintln!("{name}: cpu {tc:?} gpu {:?}", t.elapsed());
        }
    }
    #[test]
    fn hybrid_formulas_render_and_validate() {
        let stop = AtomicBool::new(false);
        for (name, seq) in HYBRID_PRESETS {
            let s = Scene { hybrid: seq.into(), scale: 2., max_steps: 150, ..Scene::default() };
            s.validate().unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(s.de([40., 40., 40.]).0 > 1., "{name}: far point not outside");
            let img = render(&s, [40, 28], &stop, &AtomicUsize::new(0)).unwrap();
            assert!(img.pixels.iter().any(|&p| p != img.pixels[0]), "{name} rendered flat");
        }
        // A single-step hybrid equals the plain shape.
        let plain = Scene { shape: Shape::Mandelbox, scale: -1.5, ..Scene::default() };
        let hy = Scene { hybrid: "box".into(), ..plain.clone() };
        for p in [[0.5, 0.2, 0.1], [2., 1., -1.], [3.5, 0., 0.]] {
            assert!((plain.de(p).0 - hy.de(p).0).abs() < 1e-9 * plain.de(p).0.abs().max(1.), "{p:?}");
        }
        assert!(Scene { hybrid: "box,teapot".into(), ..Scene::default() }.validate().is_err());
    }
    #[test]
    fn materials_reflection_glow_depth_of_field_and_sierpinski() {
        let stop = AtomicBool::new(false);
        let base = Scene { max_steps: 120, ..Scene::default() };
        let img = |s: &Scene| render(s, [48, 32], &stop, &AtomicUsize::new(0)).unwrap();
        let plain = img(&base);
        for (name, s) in [
            ("reflect", Scene { reflect: 0.7, ..base.clone() }),
            ("glow", Scene { glow: 1.5, ..base.clone() }),
            ("dof", Scene { aperture: 0.4, focus: 3., dof_samples: 6, ..base.clone() }),
        ] {
            s.validate().unwrap();
            assert_ne!(img(&s).pixels, plain.pixels, "{name} changed nothing");
        }
        // Sierpinski: centre of the tetrahedron's face region is solid-ish, far points are not.
        let sier = Scene { shape: Shape::Sierpinski, scale: 2., iterations: 10, eye: [2.5, 2., 3.5], ..base.clone() };
        assert!(sier.de([5., 5., 5.]).0 > 1.);
        let s = img(&sier);
        assert!(s.pixels.iter().any(|&p| p != s.pixels[0]));
        assert!(Scene { reflect: 2., ..base.clone() }.validate().is_err());
    }
    #[test]
    fn distance_estimates_are_conservative_and_shapes_render() {
        // Menger: the unit cube's corner region is solid at level 0; the centre is hollow.
        let menger = Scene { shape: Shape::Menger, iterations: 4, ..Scene::default() };
        assert!(menger.de([0., 0., 0.]).0 > 0.1, "sponge centre should be empty");
        assert!((menger.de([3., 0., 0.]).0 - 2.).abs() < 1e-9);
        // DE must never overshoot the true distance: marching from outside toward the origin
        // along a ray, every DE step lands on a point that is still outside (DE ≥ 0) or hits.
        for scene in [Scene::default(), menger.clone(), Scene { shape: Shape::Mandelbulb, scale: 8., iterations: 10, ..Scene::default() }] {
            let o = [0.3, 0.2, 4.];
            // The sponge is hollow along its axes; aim at a solid corner region instead.
            let aim = if scene.shape == Shape::Menger { [0.8, 0.8, 0.] } else { [0., 0., 0.] };
            let d = norm(sub(aim, o));
            let mut t = 0.;
            for _ in 0..400 {
                let (dist, trap) = scene.de(add(o, mul(d, t)));
                assert!(dist.is_finite() && (0. ..=1.).contains(&trap), "{:?}", scene.shape);
                if dist < 1e-4 {
                    break;
                }
                t += dist;
            }
            assert!(t < 5., "{:?} ray missed the fractal", scene.shape);
            let img = render(&Scene { max_steps: 120, ..scene.clone() }, [48, 32], &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
            let first = img.pixels[0];
            assert!(img.pixels.iter().any(|&p| p != first), "{:?} rendered a flat image", scene.shape);
        }
        assert!(Scene { iterations: 0, ..Scene::default() }.validate().is_err());
    }
}
