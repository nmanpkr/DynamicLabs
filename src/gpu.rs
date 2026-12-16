//! Optional GPU path for dense Mandelbrot frames: perturbation around the CPU's high-precision
//! reference orbit, with f32 deltas and rebasing, in a WGSL compute shader. The GPU returns the
//! raw per-sample results (iteration, final z, scaled derivative); colouring stays on the CPU so
//! retained fields, instant recolouring and the colour code are shared with the CPU renderer.
//! Optional second-order shortcuts accelerate tested deep views; wider views retain
//! ordinary perturbation. This float32 path is not bit-identical to CPU f64 rendering.
//!
//! Limits (anything outside falls back to the CPU): Mandelbrot only, no custom formula, flat
//! (non-sphere) mapping, span ≥ 1e-30 (f32 deltas), iteration cap ≤ 1,000,000.
use eframe::egui_wgpu::wgpu;
use std::sync::OnceLock;
use wgpu::util::DeviceExt;

pub const MIN_SPAN: f64 = 1e-30;
pub const MAX_ITERATIONS: usize = 1_000_000;

const SHADER: &str = r#"
struct Params {
    w: u32, h: u32, limit: u32, ref_len: u32,
    samples: u32, track: u32, row0: u32, rows: u32,
    span: f32, aspect: f32, pix: f32, pad: f32,
};
@group(0) @binding(0) var<uniform> P: Params;
@group(0) @binding(1) var<storage, read> zref: array<vec2<f32>>;
@group(0) @binding(2) var<storage, read_write> results: array<f32>;
@group(0) @binding(3) var<storage, read> shortcuts: array<f32>;

fn cmul(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x);
}
fn qc(at: u32) -> vec2<f32> { return vec2<f32>(shortcuts[at],shortcuts[at+1u]); }

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let s = P.samples;
    let per_row = P.w * s * s;
    let idx = gid.x;
    if (idx >= per_row * P.rows) { return; }
    let row = P.row0 + idx / per_row;
    let k = idx % per_row;
    let px = k / (s * s);
    let sub = k % (s * s);
    let sx = sub % s;
    let sy = sub / s;
    let fx = (f32(px) + (f32(sx) + 0.5) / f32(s)) / f32(P.w) - 0.5;
    let fy = (0.5 - (f32(row) + (f32(sy) + 0.5) / f32(s)) / f32(P.h)) * P.aspect;
    let dc = vec2<f32>(fx, fy) * P.span;
    let last = P.ref_len - 1u;
    var dz = vec2<f32>(0.0, 0.0);
    var der = vec2<f32>(0.0, 0.0);
    var m = 0u;
    var n = 0u;
    var r = 0.0;
    var z = vec2<f32>(0.0, 0.0);
    var escaped = 0.0;
    loop {
        if (n >= P.limit) { break; }
        z = zref[m] + dz;
        r = dot(z, z);
        if (r > 4.0) { escaped = 1.0; break; }
        if (r < dot(dz, dz) || m == last) { dz = z; m = 0u; }
        var best = 0u;
        var jump = 0u;
        if (m > 0u && P.pad > 1.0) {
            let k = m-1u;
            var level = 1u;
            var len = 2u;
            loop {
                if (level >= u32(P.pad) || k % len != 0u || n+len > P.limit || m+len > last) { break; }
                let at = 32u + (u32(shortcuts[level]) + k/len)*12u;
                if (dot(dz,dz) >= shortcuts[at+10u] || shortcuts[at+10u] <= 0.0) { break; }
                best = at;
                jump = len;
                level = level+1u;
                len = len*2u;
            }
        }
        // Two/four ordinary iterations cost less than this polynomial evaluation.
        if (jump >= 8u) {
            let a = qc(best);
            let b = qc(best+2u);
            let cc = qc(best+4u);
            let d = qc(best+6u);
            let e = qc(best+8u);
            if (P.track == 1u) {
                let pw = a+2.0*cmul(cc,dz)+cmul(d,dc);
                let pc = b+cmul(d,dz)+2.0*cmul(e,dc);
                der = cmul(pw,der)+P.pix*pc;
            }
            dz = cmul(a,dz)+cmul(b,dc)+cmul(cc,cmul(dz,dz))+cmul(d,cmul(dz,dc))+cmul(e,cmul(dc,dc));
            m = m+jump;
            n = n+jump;
            continue;
        }
        if (P.track == 1u) { der = 2.0 * cmul(z, der) + vec2<f32>(P.pix, 0.0); }
        dz = cmul(2.0 * zref[m] + dz, dz) + dc;
        m = m + 1u;
        n = n + 1u;
    }
    // The final permitted step may escape too. Reconstruct it even when the
    // iteration budget, rather than the loop's escape check, ended the orbit.
    z = zref[m] + dz;
    r = dot(z,z);
    escaped = select(0.0,1.0,r > 4.0);
    let o = (idx + (P.row0 * per_row)) * 7u;
    results[o] = f32(n);
    results[o + 1u] = r;
    results[o + 2u] = escaped;
    results[o + 3u] = z.x;
    results[o + 4u] = z.y;
    results[o + 5u] = der.x;
    results[o + 6u] = der.y;
}
"#;

pub(crate) struct Gpu {
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    name: String,
}

pub(crate) fn block_on<F: std::future::Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

pub(crate) fn gpu() -> Option<&'static Gpu> {
    static GPU: OnceLock<Option<Gpu>> = OnceLock::new();
    GPU.get_or_init(|| {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        }))
        .ok()?;
        let name = adapter.get_info().name;
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("dense-gpu"),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .ok()?;
        let make = |label: &str, src: &str| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(src.into()) });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let pipeline = make("perturb", SHADER);
        Some(Gpu { device, queue, pipeline, name })
    })
    .as_ref()
}

/// The adapter name, or None when no GPU is usable.
pub fn adapter() -> Option<String> {
    gpu().map(|g| g.name.clone())
}

/// Raw per-sample result: (iterations, |z|², escaped, z, derivative × pixel).
pub type Raw = (usize, f64, bool, [f64; 2], [f64; 2]);

/// Run the perturbation shader for a w×h frame with `samples`² samples per pixel. `zref` is the
/// reference orbit at the frame centre. Returns samples row-major (pixel, then sub-sample),
/// or None if the GPU is unavailable or the job is cancelled.
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub fn perturb(zref: &[[f64; 2]], size: [usize; 2], samples: usize, span: f64, limit: usize, track: bool, cancel: &std::sync::atomic::AtomicBool, progress: &std::sync::atomic::AtomicUsize) -> Option<Vec<Raw>> {
    perturb_with_quadratic(zref,size,samples,span,limit,track,false,cancel,progress)
}
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub fn perturb_with_quadratic(zref: &[[f64; 2]], size: [usize; 2], samples: usize, span: f64, limit: usize, track: bool, quadratic: bool, cancel: &std::sync::atomic::AtomicBool, progress: &std::sync::atomic::AtomicUsize) -> Option<Vec<Raw>> {
    perturb_reusing(zref,size,samples,span,limit,track,quadratic,None,cancel,progress)
}
pub(crate) struct ShortcutTable {
    radius: f64,
    buffer: wgpu::Buffer,
    levels: usize,
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn perturb_reusing(zref: &[[f64; 2]], size: [usize; 2], samples: usize, span: f64, limit: usize, track: bool, quadratic: bool, mut cache: Option<&mut Option<ShortcutTable>>, cancel: &std::sync::atomic::AtomicBool, progress: &std::sync::atomic::AtomicUsize) -> Option<Vec<Raw>> {
    use std::sync::atomic::Ordering;
    let g = gpu()?;
    let [w, h] = size;
    let per_row = w * samples * samples;
    let total = per_row * h;
    let pipeline = &g.pipeline;
    let refs: Vec<f32> = zref.iter().flat_map(|z| [z[0] as f32, z[1] as f32]).collect();
    let bytes = |v: &[f32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    let ref_buf = g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("zref"), contents: &bytes(&refs), usage: wgpu::BufferUsages::STORAGE });
    // Float32 shortcut coefficients amplify rounding in wider, sensitive views.
    // Retain ordinary perturbation there; enable the new path only at tested depths.
    let cmax = 0.5*span*(1f64).hypot(h as f64/w as f64);
    let existing = cache.as_ref().and_then(|c| c.as_ref()).filter(|t| quadratic && span <= 1e-18 && t.radius >= cmax && t.radius <= cmax*4.);
    let (qbuf,qlevels) = if let Some(t) = existing { (t.buffer.clone(),t.levels) } else {
    let (qdata, qlevels) = if quadratic && span <= 1e-18 {
        let rounded: Vec<_> = zref.iter().map(|z| z.map(|x| (x as f32) as f64)).collect();
        crate::detail::quadratic::Quadratic::build(&rounded,cmax,1e-12,cancel).map_or_else(||(vec![0.;32],0),|q|q.gpu_data())
    } else { (vec![0.;32],0) };
    let qbytes = bytes(&qdata);
    // Unsupported/oversized tables fall back to the unchanged ordinary GPU loop.
    let (qbytes, qlevels) = if qbytes.len() as u64 > g.device.limits().max_storage_buffer_binding_size as u64 {
        (vec![0;128],0)
    } else { (qbytes,qlevels) };
    let qbuf = g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("quadratic shortcuts"), contents: &qbytes, usage: wgpu::BufferUsages::STORAGE });
    if quadratic && span <= 1e-18 {
        if let Some(c) = cache.as_deref_mut() { *c = Some(ShortcutTable {radius:cmax,buffer:qbuf.clone(),levels:qlevels}); }
    }
    (qbuf,qlevels)
    };
    let out_size = (total * 7 * 4) as u64;
    if out_size > g.device.limits().max_storage_buffer_binding_size as u64 || out_size > g.device.limits().max_buffer_size {
        return None;
    }
    let out_buf = g.device.create_buffer(&wgpu::BufferDescriptor { label: Some("out"), size: out_size, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
    let read_buf = g.device.create_buffer(&wgpu::BufferDescriptor { label: Some("read"), size: out_size, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    // Strips sized so each submission stays well under driver timeouts.
    let work_per_row = (per_row * limit.max(1)) as f64;
    let rows_per = ((4e9 / work_per_row) as usize).min(65535 * 64 / per_row.max(1)).clamp(1, h);
    let mut row0 = 0;
    while row0 < h {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let rows = rows_per.min(h - row0);
        let mut p = Vec::with_capacity(48);
        for v in [w as u32, h as u32, limit as u32, zref.len() as u32, samples as u32, track as u32, row0 as u32, rows as u32] {
            p.extend_from_slice(&v.to_le_bytes());
        }
        for v in [span as f32, h as f32 / w as f32, (span / w as f64) as f32, qlevels as f32] {
            p.extend_from_slice(&f32::to_le_bytes(v));
        }
        let ubuf = g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("params"), contents: &p, usage: wgpu::BufferUsages::UNIFORM });
        let bind = g.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: ref_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: out_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: qbuf.as_entire_binding() },
            ],
        });
        let mut enc = g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind, &[]);
            let groups = (per_row * rows).div_ceil(64) as u32;
            pass.dispatch_workgroups(groups, 1, 1);
        }
        g.queue.submit([enc.finish()]);
        g.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        row0 += rows;
        progress.store(row0, Ordering::Relaxed);
    }
    let mut enc = g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    enc.copy_buffer_to_buffer(&out_buf, 0, &read_buf, 0, out_size);
    g.queue.submit([enc.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    read_buf.map_async(wgpu::MapMode::Read, .., move |r| {
        let _ = tx.send(r.is_ok());
    });
    g.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
    if !rx.recv().ok()? {
        return None;
    }
    let view = read_buf.get_mapped_range(..).ok()?;
    let f: Vec<f32> = view.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    drop(view);
    read_buf.unmap();
    Some(
        f.chunks_exact(7)
            .map(|v| (v[0] as usize, v[1] as f64, v[2] > 0.5, [v[3] as f64, v[4] as f64], [v[5] as f64, v[6] as f64]))
            .collect(),
    )
}

/// Complex helpers and the escape loop for custom formulas; `formula` is appended per program.
const FORMULA_SHADER: &str = r#"
struct Params {
    w: u32, h: u32, limit: u32, samples: u32,
    row0: u32, rows: u32, pixel_c: u32, pad: u32,
    cx: f32, cy: f32, span: f32, aspect: f32,
    kx: f32, ky: f32, bailout2: f32, converge: f32,
};
@group(0) @binding(0) var<uniform> P: Params;
@group(0) @binding(1) var<storage, read_write> results: array<f32>;

fn cmul(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> { return vec2<f32>(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x); }
fn cdiv(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> { let d = dot(b, b); return vec2<f32>(a.x * b.x + a.y * b.y, a.y * b.x - a.x * b.y) / d; }
fn cexp(a: vec2<f32>) -> vec2<f32> { return exp(a.x) * vec2<f32>(cos(a.y), sin(a.y)); }
fn clog(a: vec2<f32>) -> vec2<f32> { return vec2<f32>(log(length(a)), atan2(a.y, a.x)); }
fn csin(a: vec2<f32>) -> vec2<f32> { return vec2<f32>(sin(a.x) * cosh(a.y), cos(a.x) * sinh(a.y)); }
fn ccos(a: vec2<f32>) -> vec2<f32> { return vec2<f32>(cos(a.x) * cosh(a.y), -sin(a.x) * sinh(a.y)); }
fn ctan(a: vec2<f32>) -> vec2<f32> { return cdiv(csin(a), ccos(a)); }
fn csinh(a: vec2<f32>) -> vec2<f32> { return vec2<f32>(sinh(a.x) * cos(a.y), cosh(a.x) * sin(a.y)); }
fn ccosh(a: vec2<f32>) -> vec2<f32> { return vec2<f32>(cosh(a.x) * cos(a.y), sinh(a.x) * sin(a.y)); }
fn csqrt(a: vec2<f32>) -> vec2<f32> {
    let r = length(a);
    let s = select(1.0, -1.0, a.y < 0.0);
    return vec2<f32>(sqrt(max((r + a.x) * 0.5, 0.0)), s * sqrt(max((r - a.x) * 0.5, 0.0)));
}
fn cpow(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> { if (dot(a, a) == 0.0) { return vec2<f32>(0.0); } return cexp(cmul(b, clog(a))); }
fn cpowi(a: vec2<f32>, k: i32) -> vec2<f32> {
    var r = vec2<f32>(1.0, 0.0);
    var b = a;
    var e = abs(k);
    loop { if (e == 0) { break; } if ((e & 1) == 1) { r = cmul(r, b); } b = cmul(b, b); e = e >> 1u; }
    if (k < 0) { return cdiv(vec2<f32>(1.0, 0.0), r); }
    return r;
}
fn cabsc(a: vec2<f32>) -> vec2<f32> { return abs(a); }
fn conj(a: vec2<f32>) -> vec2<f32> { return vec2<f32>(a.x, -a.y); }
fn cre(a: vec2<f32>) -> vec2<f32> { return vec2<f32>(a.x, 0.0); }
fn cim(a: vec2<f32>) -> vec2<f32> { return vec2<f32>(a.y, 0.0); }
fn cnorm(a: vec2<f32>) -> vec2<f32> { return vec2<f32>(dot(a, a), 0.0); }

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let s = P.samples;
    let per_row = P.w * s * s;
    let idx = gid.x;
    if (idx >= per_row * P.rows) { return; }
    let row = P.row0 + idx / per_row;
    let k = idx % per_row;
    let px = k / (s * s);
    let sub = k % (s * s);
    let fx = (f32(px) + (f32(sub % s) + 0.5) / f32(s)) / f32(P.w) - 0.5;
    let fy = (0.5 - (f32(row) + (f32(sub / s) + 0.5) / f32(s)) / f32(P.h)) * P.aspect;
    let p = vec2<f32>(P.cx, P.cy) + vec2<f32>(fx, fy) * P.span;
    let kk = vec2<f32>(P.kx, P.ky);
    var z = select(p, kk, P.pixel_c == 1u);
    let c = select(kk, p, P.pixel_c == 1u);
    var n = 0u;
    var r = 0.0;
    var state = 0.0;
    loop {
        if (n >= P.limit) { break; }
        r = dot(z, z);
        if (r > P.bailout2 || r != r) { state = 1.0; break; }
        let next = formula(z, c, n);
        if (P.converge > 0.0) {
            let d = dot(next - z, next - z);
            if (d < P.converge) { z = next; r = d; state = 2.0; break; }
        }
        z = next;
        n = n + 1u;
    }
    let o = (idx + P.row0 * per_row) * 7u;
    results[o] = f32(n);
    results[o + 1u] = r;
    results[o + 2u] = state;
    results[o + 3u] = z.x;
    results[o + 4u] = z.y;
    results[o + 5u] = 0.0;
    results[o + 6u] = 0.0;
}
"#;

/// Settings for a custom-formula GPU frame.
pub struct FormulaJob {
    pub size: [usize; 2],
    pub samples: usize,
    pub center: [f64; 2],
    pub span: f64,
    /// The constant: z₀ on Mandelbrot planes, c on Julia/Newton planes.
    pub k: [f64; 2],
    pub pixel_c: bool,
    pub bailout: f64,
    pub converge: f64,
    pub limit: usize,
}
/// Raw formula result: (iterations, |z|² or |Δz|², state 0 bounded / 1 escaped / 2 converged, z).
pub type FormulaRaw = (usize, f64, u8, [f64; 2]);
/// Run a custom formula (compiled to WGSL) on the GPU; None if unavailable or cancelled.
/// Compile (once per source) a compute pipeline, or None if the WGSL fails validation.
fn cached_pipeline(g: &Gpu, source: &str) -> Option<wgpu::ComputePipeline> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static PIPELINES: Mutex<Option<HashMap<String, wgpu::ComputePipeline>>> = Mutex::new(None);
    let mut cache = PIPELINES.lock().ok()?;
    let map = cache.get_or_insert_with(HashMap::new);
    if !map.contains_key(source) {
        let scope = g.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = g.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(source.to_owned().into()) });
        let p = g.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: None, layout: None, module: &module, entry_point: Some("main"), compilation_options: Default::default(), cache: None });
        if let Some(e) = block_on(scope.pop()) {
            eprintln!("gpu shader rejected: {e}");
            return None;
        }
        map.insert(source.to_owned(), p);
    }
    Some(map[source].clone())
}
/// Run a one-u32-per-pixel compute shader (binding 0: uniforms from `params(row0, rows)`,
/// binding 1: output) over row bands sized by `row_cost` (rough work per row).
pub fn raster(source: &str, size: [usize; 2], row_cost: f64, cancel: &std::sync::atomic::AtomicBool, progress: &std::sync::atomic::AtomicUsize, params: impl Fn(usize, usize) -> Vec<u8>) -> Option<Vec<u32>> {
    use std::sync::atomic::Ordering;
    let g = gpu()?;
    let pipeline = cached_pipeline(g, source)?;
    let [w, h] = size;
    let out_size = (w * h * 4) as u64;
    if out_size > g.device.limits().max_storage_buffer_binding_size as u64 || out_size > g.device.limits().max_buffer_size {
        return None;
    }
    let out_buf = g.device.create_buffer(&wgpu::BufferDescriptor { label: Some("out"), size: out_size, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
    let read_buf = g.device.create_buffer(&wgpu::BufferDescriptor { label: Some("read"), size: out_size, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let rows_per = ((2e9 / row_cost.max(1.)) as usize).min(65535 * 64 / w.max(1)).clamp(1, h);
    let mut row0 = 0;
    while row0 < h {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let rows = rows_per.min(h - row0);
        let ubuf = g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("params"), contents: &params(row0, rows), usage: wgpu::BufferUsages::UNIFORM });
        let bind = g.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: out_buf.as_entire_binding() }],
        });
        let mut enc = g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups((w * rows).div_ceil(64) as u32, 1, 1);
        }
        g.queue.submit([enc.finish()]);
        g.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        row0 += rows;
        progress.store(row0, Ordering::Relaxed);
    }
    let mut enc = g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    enc.copy_buffer_to_buffer(&out_buf, 0, &read_buf, 0, out_size);
    g.queue.submit([enc.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    read_buf.map_async(wgpu::MapMode::Read, .., move |r| {
        let _ = tx.send(r.is_ok());
    });
    g.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
    if !rx.recv().ok()? {
        return None;
    }
    let view = read_buf.get_mapped_range(..).ok()?;
    let px = view.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    drop(view);
    read_buf.unmap();
    Some(px)
}
pub fn formula(program: &crate::formula::Program, job: &FormulaJob, cancel: &std::sync::atomic::AtomicBool, progress: &std::sync::atomic::AtomicUsize) -> Option<Vec<FormulaRaw>> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;
    let g = gpu()?;
    // Compiled pipelines per formula source.
    static PIPELINES: Mutex<Option<HashMap<String, wgpu::ComputePipeline>>> = Mutex::new(None);
    let source = format!("{}\n{}", FORMULA_SHADER, program.to_wgsl());
    let pipeline = {
        let mut cache = PIPELINES.lock().ok()?;
        let map = cache.get_or_insert_with(HashMap::new);
        if !map.contains_key(&source) {
            let scope = g.device.push_error_scope(wgpu::ErrorFilter::Validation);
            let module = g.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("formula"), source: wgpu::ShaderSource::Wgsl(source.clone().into()) });
            let p = g.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some("formula"), layout: None, module: &module, entry_point: Some("main"), compilation_options: Default::default(), cache: None });
            if block_on(scope.pop()).is_some() {
                return None;
            }
            map.insert(source.clone(), p);
        }
        map[&source].clone()
    };
    let [w, h] = job.size;
    let s = job.samples.max(1);
    let per_row = w * s * s;
    let total = per_row * h;
    let out_size = (total * 7 * 4) as u64;
    if out_size > g.device.limits().max_storage_buffer_binding_size as u64 || out_size > g.device.limits().max_buffer_size {
        return None;
    }
    let out_buf = g.device.create_buffer(&wgpu::BufferDescriptor { label: Some("out"), size: out_size, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
    let read_buf = g.device.create_buffer(&wgpu::BufferDescriptor { label: Some("read"), size: out_size, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let work_per_row = (per_row * job.limit.max(1)) as f64 * 4.;
    let rows_per = ((4e9 / work_per_row) as usize).min(65535 * 64 / per_row.max(1)).clamp(1, h);
    let mut row0 = 0;
    while row0 < h {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let rows = rows_per.min(h - row0);
        let mut p = Vec::with_capacity(64);
        for v in [w as u32, h as u32, job.limit as u32, s as u32, row0 as u32, rows as u32, job.pixel_c as u32, 0] {
            p.extend_from_slice(&v.to_le_bytes());
        }
        for v in [job.center[0] as f32, job.center[1] as f32, job.span as f32, h as f32 / w as f32, job.k[0] as f32, job.k[1] as f32, (job.bailout * job.bailout).min(1e30) as f32, job.converge as f32] {
            p.extend_from_slice(&v.to_le_bytes());
        }
        let ubuf = g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("params"), contents: &p, usage: wgpu::BufferUsages::UNIFORM });
        let bind = g.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: out_buf.as_entire_binding() }],
        });
        let mut enc = g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups((per_row * rows).div_ceil(64) as u32, 1, 1);
        }
        g.queue.submit([enc.finish()]);
        g.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        row0 += rows;
        progress.store(row0, Ordering::Relaxed);
    }
    let mut enc = g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    enc.copy_buffer_to_buffer(&out_buf, 0, &read_buf, 0, out_size);
    g.queue.submit([enc.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    read_buf.map_async(wgpu::MapMode::Read, .., move |r| {
        let _ = tx.send(r.is_ok());
    });
    g.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
    if !rx.recv().ok()? {
        return None;
    }
    let view = read_buf.get_mapped_range(..).ok()?;
    let f: Vec<f32> = view.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    drop(view);
    read_buf.unmap();
    Some(f.chunks_exact(7).map(|v| (v[0] as usize, v[1] as f64, v[2] as u8, [v[3] as f64, v[4] as f64])).collect())
}
