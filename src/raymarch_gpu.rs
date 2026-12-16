//! GPU (WGSL compute) port of the 3D ray marcher in `raymarch.rs`: the same distance estimates,
//! hybrids, shading, soft shadows, one mirror bounce, glow, fog and thin-lens depth of field, in
//! f32. The distance function is generated per scene (shape or hybrid step sequence), compiled
//! once and cached. Returns None when no GPU is available or the shader fails, so callers fall
//! back to the CPU renderer.
use crate::raymarch::{Scene, Shape};
use eframe::egui::{Color32, ColorImage};
use std::sync::atomic::{AtomicBool, AtomicUsize};

const PRELUDE: &str = r#"
struct Params {
    eye: vec4<f32>, fwd: vec4<f32>, right: vec4<f32>, up: vec4<f32>, light: vec4<f32>,
    base: vec4<f32>, accent: vec4<f32>, bg: vec4<f32>, misc: vec4<f32>,
    dims: vec4<u32>, opts: vec4<u32>,
};
@group(0) @binding(0) var<uniform> P: Params;
@group(0) @binding(1) var<storage, read_write> out: array<u32>;
// eye.w = tan(fov/2), fwd.w = pixel angle, right.w = far, up.w = detail, light.w = fog,
// base.w = reflect, accent.w = glow, bg.w = aperture, misc = (scale, power, focus, escape),
// dims = (w, h, row0, rows), opts = (max steps, iterations, dof samples, shadows).

// Returns |z|² after the box fold (the Mandelbox orbit trap).
fn box_step(z: ptr<function, vec3<f32>>, dr: ptr<function, f32>, p: vec3<f32>) -> f32 {
    var q = clamp(*z, vec3<f32>(-1.0), vec3<f32>(1.0)) * 2.0 - *z;
    let r2 = dot(q, q);
    if (r2 < 0.25) { q = q * 4.0; *dr = *dr * 4.0; } else if (r2 < 1.0) { q = q / r2; *dr = *dr / r2; }
    *z = q * P.misc.x + p;
    *dr = *dr * abs(P.misc.x) + 1.0;
    return r2;
}
fn bulb_step(z: ptr<function, vec3<f32>>, dr: ptr<function, f32>, p: vec3<f32>, pw: f32) {
    let r = max(length(*z), 1e-30);
    let theta = acos(clamp((*z).z / r, -1.0, 1.0)) * pw;
    let phi = atan2((*z).y, (*z).x) * pw;
    *dr = pow(r, pw - 1.0) * pw * *dr + 1.0;
    let zr = pow(r, pw);
    *z = zr * vec3<f32>(sin(theta) * cos(phi), sin(theta) * sin(phi), cos(theta)) + p;
}
fn sier_fold(z: vec3<f32>) -> vec3<f32> {
    var q = z;
    if (q.x + q.y < 0.0) { q = vec3<f32>(-q.y, -q.x, q.z); }
    if (q.x + q.z < 0.0) { q = vec3<f32>(-q.z, q.y, -q.x); }
    if (q.y + q.z < 0.0) { q = vec3<f32>(q.x, -q.z, -q.y); }
    return q;
}
fn de_mandelbox(p: vec3<f32>) -> vec2<f32> {
    var z = p; var dr = 1.0; var trap = 1e30;
    for (var i = 0u; i < P.opts.y; i++) {
        trap = min(trap, box_step(&z, &dr, p));
    }
    return vec2<f32>(length(z) / abs(dr), min(sqrt(trap), 1.0));
}
fn bx(q: vec3<f32>) -> f32 {
    let d = abs(q) - vec3<f32>(1.0);
    return length(max(d, vec3<f32>(0.0))) + min(max(d.x, max(d.y, d.z)), 0.0);
}
fn de_menger(p: vec3<f32>) -> vec2<f32> {
    var d = bx(p); var s = 1.0; var trap = 1.0;
    for (var k = 0u; k < min(P.opts.y, 8u); k++) {
        let ps = p * s;
        let a = ps - 2.0 * floor(ps / 2.0) - vec3<f32>(1.0);
        s = s * 3.0;
        let r = abs(vec3<f32>(1.0) - 3.0 * abs(a));
        let c = (min(max(r.x, r.y), min(max(r.y, r.z), max(r.z, r.x))) - 1.0) / s;
        if (c > d) { d = c; trap = f32(k) / 8.0; }
    }
    return vec2<f32>(d, trap);
}
fn de_sierpinski(p: vec3<f32>) -> vec2<f32> {
    var s = abs(P.misc.x); if (s < 1.1) { s = 2.0; }
    var z = p; var trap = 1e30;
    for (var i = 0u; i < P.opts.y; i++) {
        z = sier_fold(z) * s - vec3<f32>(s - 1.0);
        trap = min(trap, dot(z, z));
    }
    return vec2<f32>(length(z) * pow(s, -f32(P.opts.y)), min(sqrt(trap) / 4.0, 1.0));
}
fn de_mandelbulb(p: vec3<f32>) -> vec2<f32> {
    var pw = abs(P.misc.x); if (pw < 2.0) { pw = 8.0; }
    var z = p; var dr = 1.0; var r = 0.0; var trap = 1e30;
    for (var i = 0u; i < P.opts.y; i++) {
        r = length(z);
        trap = min(trap, r);
        if (r > 2.0) { break; }
        bulb_step(&z, &dr, p, pw);
    }
    return vec2<f32>(0.5 * log(max(r, 1e-30)) * r / dr, min(trap, 1.0));
}
"#;

const SHADING: &str = r#"
fn normal(p: vec3<f32>, h: f32) -> vec3<f32> {
    let e = vec2<f32>(h, 0.0);
    return normalize(vec3<f32>(
        de(p + e.xyy).x - de(p - e.xyy).x,
        de(p + e.yxy).x - de(p - e.yxy).x,
        de(p + e.yyx).x - de(p - e.yyx).x));
}
fn shadow(p: vec3<f32>, l: vec3<f32>) -> f32 {
    var t = 1e-3; var k = 1.0;
    for (var i = 0; i < 64; i++) {
        let h = de(p + l * t).x;
        if (h < 1e-5) { return 0.0; }
        k = min(k, 10.0 * h / t);
        t = t + clamp(h, 1e-3, 0.3);
        if (t > 8.0) { break; }
    }
    return clamp(k, 0.0, 1.0);
}
struct Hit { c: vec3<f32>, hit: bool, p: vec3<f32>, n: vec3<f32>, t: f32 };
// One surface interaction without reflection or fog (both applied by `shade`).
fn surface(o: vec3<f32>, d: vec3<f32>, sky: vec3<f32>) -> Hit {
    let pa = P.fwd.w;
    var t = 0.0; var closest = 1e30; var steps = 0u; var trap = 0.0; var hit = false;
    for (var s = 0u; s < P.opts.x; s++) {
        let r = de(o + d * t);
        if (r.x < max(t * pa * P.up.w, 1e-6)) { hit = true; steps = s; trap = r.y; break; }
        closest = min(closest, r.x / max(t * pa, 1e-9));
        t = t + r.x * 0.9;
        if (t > P.right.w) { break; }
    }
    var h: Hit;
    h.hit = hit; h.t = t;
    if (!hit) {
        var g = 0.0;
        if (P.accent.w > 0.0 && closest < 1e29) { g = P.accent.w * exp(-closest / 40.0); }
        h.c = sky + P.accent.xyz * g;
        return h;
    }
    let p = o + d * t;
    let n = normal(p, max(t * pa * 0.5, 1e-6));
    let light = P.light.xyz;
    let diffuse = max(dot(n, light), 0.0);
    var sh = 1.0;
    if (P.opts.w != 0u && diffuse > 0.0) { sh = shadow(p + n * (t * pa * 2.0), light); }
    let ao = 1.0 - pow(f32(steps) / f32(P.opts.x), 0.6);
    let spec = pow(max(dot(n, normalize(light - d)), 0.0), 40.0) * sh;
    let surf = P.base.xyz * (1.0 - trap) + P.accent.xyz * trap;
    h.c = surf * (0.18 * ao + 0.9 * diffuse * sh) + vec3<f32>(0.6 * spec);
    h.p = p; h.n = n;
    return h;
}
fn fog(c: vec3<f32>, h: Hit, sky: vec3<f32>) -> vec3<f32> {
    if (!h.hit) { return c; }
    let f = 1.0 - exp(-P.light.w * h.t * h.t);
    return c * (1.0 - f) + sky * f;
}
fn shade(o: vec3<f32>, d: vec3<f32>, sky: vec3<f32>) -> vec3<f32> {
    let h = surface(o, d, sky);
    var c = h.c;
    if (h.hit && P.base.w > 0.0) {
        let r = d - h.n * (2.0 * dot(d, h.n));
        let fresnel = P.base.w * (0.3 + 0.7 * min(pow(1.0 + dot(d, h.n), 3.0), 1.0));
        let start = h.p + h.n * max(h.t * P.fwd.w * 4.0, 1e-5);
        let h2 = surface(start, r, sky);
        c = c * (1.0 - fresnel) + fog(h2.c, h2, sky) * fresnel;
    }
    return fog(c, h, sky);
}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = P.dims.x; let hgt = P.dims.y;
    if (gid.x >= w * P.dims.w) { return; }
    let x = gid.x % w; let y = P.dims.z + gid.x / w;
    let half = P.eye.w;
    let u = (f32(x) + 0.5) / f32(w) * 2.0 - 1.0;
    let v = (1.0 - (f32(y) + 0.5) / f32(hgt) * 2.0) * f32(hgt) / f32(w);
    let fwd = P.fwd.xyz; let right = P.right.xyz; let up = P.up.xyz;
    let d = normalize(fwd + right * (u * half) + up * (v * half));
    let sky = P.bg.xyz * (1.0 - 0.35 * abs(v)) + P.accent.xyz * (0.05 * (1.0 - abs(v)));
    var c = vec3<f32>(0.0);
    if (P.bg.w > 0.0) {
        let fp = P.eye.xyz + d * (P.misc.z / max(dot(d, fwd), 1e-6));
        let n = P.opts.z;
        for (var k = 0u; k < n; k++) {
            let r = P.bg.w * sqrt((f32(k) + 0.5) / f32(n));
            let a = f32(k) * 2.399963229728653;
            let o = P.eye.xyz + right * (r * cos(a)) + up * (r * sin(a));
            c = c + shade(o, normalize(fp - o), sky);
        }
        c = c / f32(n);
    } else {
        c = shade(P.eye.xyz, d, sky);
    }
    let g = round(pow(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2)) * 255.0);
    out[y * w + x] = u32(g.x) | (u32(g.y) << 8u) | (u32(g.z) << 16u) | (255u << 24u);
}
"#;

/// WGSL for the scene's distance function `de(p) -> (distance, trap)`.
fn de_source(scene: &Scene) -> String {
    let steps = scene.hybrid_steps();
    if steps.is_empty() {
        let f = match scene.shape {
            Shape::Mandelbox => "de_mandelbox",
            Shape::Menger => "de_menger",
            Shape::Mandelbulb => "de_mandelbulb",
            Shape::Sierpinski => "de_sierpinski",
            Shape::Zetabulb => "de_mandelbulb", // never used: render() declines Zetabulb
        };
        return format!("fn de(p: vec3<f32>) -> vec2<f32> {{ return {f}(p); }}\n");
    }
    let mut cases = String::new();
    for (i, s) in steps.iter().enumerate() {
        let body = match *s {
            "box" => "_ = box_step(&z, &dr, p);",
            "bulb" => "bulb = true; bulb_step(&z, &dr, p, P.misc.y);",
            _ => "z = sier_fold(z) * 2.0 - vec3<f32>(1.0); dr = dr * 2.0;",
        };
        cases += &format!("            case {i}u: {{ {body} }}\n");
    }
    format!(
        r#"fn de(p: vec3<f32>) -> vec2<f32> {{
    var z = p; var dr = 1.0; var trap = 1e30; var bulb = false;
    for (var i = 0u; i < P.opts.y; i++) {{
        let r = length(z);
        if (r > P.misc.w) {{ break; }}
        trap = min(trap, r);
        switch (i % {n}u) {{
{cases}            default: {{ }}
        }}
    }}
    let r = length(z);
    var d = r / abs(dr);
    if (bulb && r > 1.0) {{ d = 0.5 * log(r) * r / abs(dr); }}
    return vec2<f32>(max(d, 0.0), min(trap / 2.0, 1.0));
}}
"#,
        n = steps.len()
    )
}

/// Render on the GPU, or None (no adapter, shader failure, cancelled) to fall back to the CPU.
pub fn render(scene: &Scene, size: [usize; 2], cancel: &AtomicBool, progress: &AtomicUsize) -> Option<ColorImage> {
    if scene.shape == Shape::Zetabulb && scene.hybrid_steps().is_empty() {
        return None; // complex ζ in f32 WGSL is not accurate enough; the CPU path renders it
    }
    let [w, h] = size;
    let v = |a: [f64; 3], w: f64| [a[0] as f32, a[1] as f32, a[2] as f32, w as f32];
    let c = |a: [u8; 3], w: f64| [a[0] as f32 / 255., a[1] as f32 / 255., a[2] as f32 / 255., w as f32];
    let cam = scene.camera(w);
    let focus = if scene.focus > 0. { scene.focus } else { cam.distance };
    let steps = scene.hybrid_steps();
    // f32 power steps overflow long before the CPU's escape radius; folds alone grow slowly.
    let escape = if steps.contains(&"bulb") { 64. } else { 1e6 };
    let floats = [
        v(scene.eye, cam.half),
        v(cam.forward, cam.pixel_angle),
        v(cam.right, cam.far),
        v(cam.up, scene.detail),
        v(cam.light, scene.fog),
        c(scene.base, scene.reflect),
        c(scene.accent, scene.glow),
        c(scene.background, scene.aperture),
        [scene.scale as f32, scene.power as f32, focus as f32, escape],
    ];
    let source = format!("{PRELUDE}\n{}\n{SHADING}", de_source(scene));
    let opts = [scene.max_steps as u32, scene.iterations as u32, scene.dof_samples as u32, scene.shadows as u32];
    // Rough per-row cost, so each dispatch stays well under driver watchdog limits.
    let samples = if scene.aperture > 0. { scene.dof_samples } else { 1 };
    let row_cost = (w * scene.max_steps * scene.iterations * samples) as f64 * if scene.reflect > 0. { 2. } else { 1. };
    let pixels = crate::gpu::raster(&source, size, row_cost, cancel, progress, |row0, rows| {
        let mut p = Vec::with_capacity(176);
        for f in floats.iter().flatten() {
            p.extend_from_slice(&f.to_le_bytes());
        }
        for u in [w as u32, h as u32, row0 as u32, rows as u32].iter().chain(&opts) {
            p.extend_from_slice(&u.to_le_bytes());
        }
        p
    })?;
    Some(ColorImage::new(size, pixels.into_iter().map(|p| {
        let [r, g, b, _] = p.to_le_bytes();
        Color32::from_rgb(r, g, b)
    }).collect()))
}
