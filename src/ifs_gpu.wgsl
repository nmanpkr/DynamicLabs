// Independent persistent chaos-game walkers; integer counts and CAS float key sums.
struct Params {
    dims: vec4<u32>, // width, height, walkers, steps per batch
    opts: vec4<u32>, // map count, batch number, points in this batch, unused
    view: vec4<f32>, // origin x/y, smoothing radius, density
    matrix: vec4<f32>,
};
struct Map { abcd: vec4<f32>, rest: vec4<f32> }; // e, f, cumulative weight, hue
struct Walker { x: f32, y: f32, hue: f32, seed: u32 };
struct Bin { count: atomic<u32>, key: atomic<u32> };
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> maps: array<Map>;
@group(0) @binding(2) var<storage, read_write> walkers: array<Walker>;
@group(0) @binding(3) var<storage, read_write> hist: array<Bin>;
@group(0) @binding(4) var<storage, read_write> output: array<vec2<f32>>;

fn next_random(seed: u32) -> u32 {
    var v = seed;
    v = v ^ (v << 13u); v = v ^ (v >> 17u); v = v ^ (v << 5u);
    return v;
}
fn add_key(k: u32, value: f32) {
    var old = atomicLoad(&hist[k].key);
    loop {
        let result = atomicCompareExchangeWeak(&hist[k].key, old, bitcast<u32>(bitcast<f32>(old) + value));
        if result.exchanged { break; }
        old = result.old_value;
    }
}
@compute @workgroup_size(64)
fn sample(@builtin(global_invocation_id) gid: vec3<u32>) {
    let id = gid.x;
    if id >= p.dims.z { return; }
    var state = walkers[id];
    if p.opts.y == 0u {
        state = Walker(0.1, 0.2, 0.5, (id + 1u) * 747796405u + 2891336453u);
        if state.seed == 0u { state.seed = 1u; }
    }
    let warmup = select(0u, 32u, p.opts.y == 0u);
    for (var i = 0u; i < p.dims.w + warmup; i++) {
        if i >= warmup && id * p.dims.w + i - warmup >= p.opts.z { break; }
        let next_seed = next_random(state.seed);
        state.seed = next_seed;
        let r = f32(next_seed >> 8u) * (1.0 / 16777216.0);
        var mi = p.opts.x - 1u;
        for (var j = 0u; j < p.opts.x; j++) {
            if r < maps[j].rest.z { mi = j; break; }
        }
        let m = maps[mi];
        let q = vec2<f32>(dot(m.abcd.xy, vec2<f32>(state.x, state.y)), dot(m.abcd.zw, vec2<f32>(state.x, state.y))) + m.rest.xy;
        state.x = q.x; state.y = q.y; state.hue = (state.hue + m.rest.w) * 0.5;
        if i < warmup { continue; }
        let d = q - p.view.xy;
        let uv = vec2<f32>(dot(p.matrix.xy, d), dot(p.matrix.zw, d));
        let pixel = vec2<f32>((uv.x + 0.5) * f32(p.dims.x), f32(p.dims.y) * 0.5 - uv.y * f32(p.dims.x));
        if all(pixel >= vec2<f32>(0.0)) && all(pixel < vec2<f32>(f32(p.dims.x), f32(p.dims.y))) {
            let k = u32(pixel.y) * p.dims.x + u32(pixel.x);
            let previous_count = atomicAdd(&hist[k].count, 1u);
            if previous_count == 0xffffffffu {
                atomicStore(&hist[p.dims.x * p.dims.y].count, 1u);
            }
            add_key(k, state.hue);
        }
    }
    walkers[id] = state;
}
@compute @workgroup_size(64)
fn density_estimate(@builtin(global_invocation_id) gid: vec3<u32>) {
    let k = gid.x + gid.y * 65535u * 64u;
    let w = p.dims.x; let h = p.dims.y;
    if k > w * h { return; }
    if k == w * h {
        output[k] = vec2<f32>(f32(atomicLoad(&hist[k].count)), 0.0);
        return;
    }
    let n = f32(atomicLoad(&hist[k].count));
    let k0 = max(p.view.w * 0.08, 1.0);
    let r = i32(floor(p.view.z * sqrt(k0 / (n + k0)) + 0.5));
    let x = i32(k % w); let y = i32(k / w);
    let lo = max(vec2<i32>(x - r, y - r), vec2<i32>(0));
    let hi = min(vec2<i32>(x + r + 1, y + r + 1), vec2<i32>(i32(w), i32(h)));
    var sum = vec2<f32>(0.0);
    for (var yy = lo.y; yy < hi.y; yy++) {
        for (var xx = lo.x; xx < hi.x; xx++) {
            let j = u32(yy) * w + u32(xx);
            sum += vec2<f32>(f32(atomicLoad(&hist[j].count)), bitcast<f32>(atomicLoad(&hist[j].key)));
        }
    }
    output[k] = sum / f32((hi.x - lo.x) * (hi.y - lo.y));
}
