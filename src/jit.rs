//! FIR → machine code (Cranelift). Same results as the VM bit for bit: plain IEEE arithmetic
//! (+ − × ÷ √, comparisons, integer ops, conversions) is emitted inline, everything Rust might
//! compute differently from a hardware instruction (powf, hypot, atan2, min/max, rem_euclid,
//! floor, transcendental functions) calls the very same Rust functions the VM uses. Emit
//! stores initialized samples inline; buffer growth, memory and parallel loops call Rust.
use crate::program::{ParLoop, Program, F1, F2, I, U2};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{types, AbiParam, Block, InstBuilder, MemFlagsData, Signature, StackSlotData, StackSlotKind, Type, UserFuncName, Value};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, Linkage, Module};
use std::collections::{HashMap, HashSet};

type Entry = unsafe extern "C" fn(*mut u64, *mut Ctx) -> i32;
/// Back-edges taken before a run is stopped as runaway.
const MAX_BACK: i64 = 20_000_000_000;
// Copy string-reference bytes from real Rust values into Sample::status. Generated
// code never assumes which word of an &str holds its pointer or length.
static EMIT_STATUS: [&str; crate::nodes::Graph::STATUS.len() + 1] = {
    let mut table = ["exploratory"; crate::nodes::Graph::STATUS.len() + 1];
    let mut i = 0;
    while i < crate::nodes::Graph::STATUS.len() {
        table[i] = crate::nodes::Graph::STATUS[i];
        i += 1;
    }
    table
};

/// What generated code and the Rust callbacks share. `tab` comes first: the code reads each
/// array's (pointer, length) from it directly.
#[repr(C)]
pub struct Ctx<'a> {
    tab: *mut [u64; 2],
    rows: *mut crate::math::Sample,
    row_len: usize,
    row_cap: usize,
    row_buf: Vec<crate::math::Sample>,
    row_hint: usize,
    tab_vec: Vec<[u64; 2]>,
    p: &'a Program,
    bodies: &'a [Entry],
    arr: Vec<Vec<u64>>,
    cells: usize,
    d: crate::math::Dataset,
    err: Option<String>,
}

pub struct Jit {
    module: Option<JITModule>,
    main: Entry,
    bodies: Vec<Entry>,
}
impl Drop for Jit {
    fn drop(&mut self) {
        if let Some(m) = self.module.take() {
            // SAFETY: no function pointers outlive the Jit (run borrows it).
            unsafe { m.free_memory() };
        }
    }
}

// SAFETY: the compiled functions only touch the memory they are passed; the module is freed
// only when the last Arc is dropped.
unsafe impl Send for Jit {}
unsafe impl Sync for Jit {}
/// Recently compiled programs (animation frames and re-renders run the same code again).
static CACHE: std::sync::Mutex<Vec<(Vec<u64>, std::sync::Arc<Jit>)>> = std::sync::Mutex::new(Vec::new());

/// Exact structural key, including float bits (NaN payloads and signed zero matter).
/// Avoid formatting thousands of instructions on every cached render. Rebuild from the
/// public program fields so editing a program can never reuse stale machine code.
fn key(p: &Program) -> Vec<u64> {
    let mut k = Vec::with_capacity(4 + p.code.len() * 4 + p.par.len() * 6);
    k.extend([p.regs as u64, p.arrays as u64, p.code.len() as u64, p.par.len() as u64]);
    for i in &p.code {
        match *i {
            I::LoadF(d, x) => k.extend([0, d as u64, x.to_bits()]),
            I::LoadU(d, x) => k.extend([1, d as u64, x]),
            I::Mov(d, a) => k.extend([2, d as u64, a as u64]),
            I::F1(d, op, a) => k.extend([3, d as u64, op as u64, a as u64]),
            I::F2(d, op, a, b) => k.extend([4, d as u64, op as u64, a as u64, b as u64]),
            I::Clamp(d, a, b, c) => k.extend([5, d as u64, a as u64, b as u64, c as u64]),
            I::Sel(d, a, b, c) => k.extend([6, d as u64, a as u64, b as u64, c as u64]),
            I::U2(d, op, a, b) => k.extend([7, d as u64, op as u64, a as u64, b as u64]),
            I::UToF(d, a) => k.extend([8, d as u64, a as u64]),
            I::FToU(d, a) => k.extend([9, d as u64, a as u64]),
            I::Time(d) => k.extend([10, d as u64]),
            I::Jmp(to) => k.extend([11, to as u64]),
            I::JmpIf0(a, to) => k.extend([12, a as u64, to as u64]),
            I::ArrNew(a, n) => k.extend([13, a as u64, n as u64]),
            I::ArrGet(d, a, n) => k.extend([14, d as u64, a as u64, n as u64]),
            I::ArrSet(a, n, v) => k.extend([15, a as u64, n as u64, v as u64]),
            I::ArrLen(d, a) => k.extend([16, d as u64, a as u64]),
            I::Emit(r) => { k.push(17); k.extend(r.map(u64::from)); }
            I::Face(r) => { k.push(18); k.extend(r.map(u64::from)); }
        }
    }
    for l in &p.par {
        k.push(l.private.len() as u64);
        for &(a, size) in &l.private { k.extend([a as u64, size as u64]); }
        k.push(l.writes.len() as u64);
        k.extend(l.writes.iter().map(|&a| a as u64));
        k.extend([l.top as u64, l.body as u64, l.body_end as u64, l.exit as u64, l.k as u64, l.count as u64]);
        if let Some(stream) = &l.stream {
            k.extend([1, stream.reg as u64]);
            stream.step.write_key(&mut k);
        } else { k.push(0); }
    }
    k
}
/// Run from the cache of compiled programs (None when `p` is not compiled yet).
pub fn run_cached(p: &Program) -> Option<Result<crate::math::Dataset, String>> {
    let key = key(p);
    let j = CACHE.lock().ok()?.iter().find(|(k, _)| *k == key).map(|(_, j)| j.clone())?;
    Some(j.run(p))
}
/// Compile `p` into the cache (false when it does not compile).
pub fn prepare(p: &Program) -> bool {
    prepared(p).is_ok()
}
/// Retain the compiled program across execution, even if other panels evict its cache entry.
pub fn prepared(p: &Program) -> Result<std::sync::Arc<Jit>, String> {
    let key = key(p);
    if let Ok(c) = CACHE.lock() {
        if let Some((_, j)) = c.iter().find(|(k, _)| *k == key) { return Ok(j.clone()); }
    }
    let j = std::sync::Arc::new(compile(p)?);
    if let Ok(mut c) = CACHE.lock() {
        if c.len() >= 8 {
            c.remove(0);
        }
        c.push((key, j.clone()));
    }
    Ok(j)
}
/// Run as machine code (tests; None when it does not compile).
#[cfg(test)]
pub fn run_now(p: &Program) -> Option<Result<crate::math::Dataset, String>> {
    prepared(p).ok().map(|j| j.run(p))
}
/// Whether `p` compiles to machine code (tests: the JIT must not silently fall back).
#[cfg(test)]
pub fn compiles(p: &Program) -> Result<(), String> {
    compile(p).map(|_| ())
}

impl Jit {
    pub(crate) fn run(&self, p: &Program) -> Result<crate::math::Dataset, String> {
        let mut r = vec![0u64; p.regs.max(1)];
        let mut cx = Ctx::new(p, &self.bodies, p.arrays, Default::default());
        // SAFETY: the code was generated for exactly this register file and context.
        let rc = unsafe { (self.main)(r.as_mut_ptr(), &mut cx) };
        status(rc, cx.err.take())?;
        cx.flush()?;
        Ok(cx.d)
    }
}
fn status(rc: i32, err: Option<String>) -> Result<(), String> {
    match rc {
        0 => Ok(()),
        2 => Err("The program ran too long (stopped after 20 billion loop steps)".into()),
        _ => Err(err.unwrap_or_else(|| "The program failed".into())),
    }
}

fn compile(p: &Program) -> Result<Jit, String> {
    let mut fb = settings::builder();
    fb.set("opt_level", "speed").map_err(|e| e.to_string())?;
    // Big programs spill more than a page of stack: touch it page by page (Windows guard pages).
    fb.set("enable_probestack", "true").map_err(|e| e.to_string())?;
    fb.set("probestack_strategy", "inline").map_err(|e| e.to_string())?;
    let isa = cranelift_native::builder()?.finish(settings::Flags::new(fb)).map_err(|e| e.to_string())?;
    let mut module = JITModule::new(JITBuilder::with_isa(isa, default_libcall_names()));
    let types = reg_types(p);
    let mut ids = vec![];
    let mut fctx = FunctionBuilderContext::new();
    let mut ctx = module.make_context();
    // Bodies of parallel loops first, then the whole program.
    let mut parts: Vec<(usize, usize, bool)> = p.par.iter().map(|l| (l.body, l.body_end, false)).collect();
    parts.push((0, p.code.len(), true));
    for (n, &(s, e, main)) in parts.iter().enumerate() {
        let ptr = module.target_config().pointer_type();
        let mut sig = module.make_signature();
        sig.params.push(AbiParam::new(ptr));
        sig.params.push(AbiParam::new(ptr));
        sig.returns.push(AbiParam::new(types::I32));
        let id = module.declare_function(&format!("f{n}"), Linkage::Local, &sig).map_err(|e| e.to_string())?;
        ctx.func.signature = sig;
        ctx.func.name = UserFuncName::user(0, id.as_u32());
        {
            let mut b = FunctionBuilder::new(&mut ctx.func, &mut fctx);
            Gen::emit(&mut b, p, &types, s, e, main)?;
            b.finalize(module.target_config());
        }
        module.define_function(id, &mut ctx).map_err(|e| format!("{e:?}"))?;
        module.clear_context(&mut ctx);
        ids.push(id);
    }
    module.finalize_definitions().map_err(|e| e.to_string())?;
    // SAFETY: each function was declared with the Entry signature.
    let f: Vec<Entry> = ids.iter().map(|&id| unsafe { std::mem::transmute::<*const u8, Entry>(module.get_finalized_function(id)) }).collect();
    let main = *f.last().unwrap();
    Ok(Jit { module: Some(module), main, bodies: f[..f.len() - 1].to_vec() })
}

/// A register is kept as f64 when anything writes a real number to it (the bits are the same
/// either way; this only saves moves between integer and float registers).
fn reg_types(p: &Program) -> Vec<Type> {
    let mut t = vec![types::I64; p.regs.max(1)];
    for i in &p.code {
        let d = match i {
            I::LoadF(d, _) | I::F1(d, _, _) | I::F2(d, _, _, _) | I::Clamp(d, _, _, _) | I::UToF(d, _) | I::Time(d) | I::ArrLen(d, _) => *d,
            I::U2(d, U2::Eq | U2::Lt, _, _) => *d,
            _ => continue,
        };
        t[d as usize] = types::F64;
    }
    t
}

struct Gen<'a, 'b> {
    b: &'a mut FunctionBuilder<'b>,
    ty: &'a [Type],
    vars: Vec<Variable>,
    regs: Value,
    ctx: Value,
    back: Variable,
    fail: Block,
    steps: Block,
    array_meta: Vec<Option<(Variable, Variable)>>,
    constants: Vec<Option<u64>>,
}

macro_rules! rust1 { ($($n:ident = $e:expr;)*) => { $(extern "C" fn $n(x: f64) -> f64 { let f: fn(f64) -> f64 = $e; f(x) })* } }
macro_rules! rust2 { ($($n:ident = $e:expr;)*) => { $(extern "C" fn $n(x: f64, y: f64) -> f64 { let f: fn(f64, f64) -> f64 = $e; f(x, y) })* } }
rust1! {
    r_sin = f64::sin; r_cos = f64::cos; r_tan = f64::tan; r_asin = f64::asin; r_acos = f64::acos; r_atan = f64::atan;
    r_sinh = f64::sinh; r_cosh = f64::cosh; r_tanh = f64::tanh; r_exp = f64::exp; r_ln = f64::ln; r_log10 = f64::log10;
    r_floor = f64::floor; r_ceil = f64::ceil; r_fract = |x| x - x.floor(); r_sign = |x| if x == 0. { 0. } else { x.signum() };
}
rust2! {
    r_pow = f64::powf; r_min = f64::min; r_max = f64::max; r_atan2 = f64::atan2; r_hypot = f64::hypot;
    r_mod = f64::rem_euclid; r_powi = |x, y| x.powi(y as i32);
    r_totallt = |x, y| f64::from(u8::from(x.total_cmp(&y).is_lt()));
}
extern "C" fn r_clamp(x: f64, lo: f64, hi: f64) -> f64 {
    crate::program::clamp(x, lo, hi)
}
extern "C" fn r_time() -> f64 {
    crate::nodes::time()
}
impl<'a> Ctx<'a> {
    fn new(p: &'a Program, bodies: &'a [Entry], arrays: usize, d: crate::math::Dataset) -> Self {
        let mut tab_vec = vec![[0u64; 2]; arrays.max(1)];
        let tab = tab_vec.as_mut_ptr();
        let mut row_buf = Vec::new();
        let rows = row_buf.as_mut_ptr();
        Ctx { tab, rows, row_len: 0, row_cap: 0, row_buf, row_hint: 16, tab_vec, p, bodies, arr: vec![vec![]; arrays], cells: 0, d, err: None }
    }
    fn sync_row_capacity(&mut self) {
        self.rows = self.row_buf.as_mut_ptr();
        self.row_cap = self.row_buf.capacity().min(crate::program::MAX_ROWS.saturating_sub(self.d.rows.len()));
    }
    fn flush(&mut self) -> Result<(), String> {
        // SAFETY: generated Emit initializes every field, including a valid static
        // status reference, before incrementing row_len. Every write checks row_cap.
        unsafe { self.row_buf.set_len(self.row_len) };
        self.row_len = 0;
        if self.d.rows.is_empty() {
            std::mem::swap(&mut self.d.rows, &mut self.row_buf);
        } else {
            self.d.rows.append(&mut self.row_buf);
        }
        self.sync_row_capacity();
        Ok(())
    }
}
extern "C" fn r_arr_new(c: *mut Ctx, a: u32, n: f64) -> i32 {
    let c = unsafe { &mut *c };
    match crate::program::arr_new(&mut c.arr, &mut c.cells, a, n) {
        Ok(()) => {
            let v = &c.arr[a as usize];
            c.tab_vec[a as usize] = [v.as_ptr() as u64, v.len() as u64];
            0
        }
        Err(e) => {
            c.err = Some(e);
            1
        }
    }
}
extern "C" fn r_grow_rows(c: *mut Ctx) -> i32 {
    let c = unsafe { &mut *c };
    let remaining = crate::program::MAX_ROWS.saturating_sub(c.d.rows.len());
    if c.row_len >= remaining {
        c.err = Some("The program emitted too many samples (at most 4 000 000)".into());
        return 1;
    }
    // Expose initialized rows while reallocating so Vec preserves them, then return
    // ownership of the spare capacity to generated code until flush.
    // Parallel chunks can contain only a handful of samples. A large initial
    // allocation per chunk makes tiny independent loops slower than Vec::push.
    let target = c.row_cap.saturating_mul(2).max(c.row_hint).min(remaining);
    unsafe { c.row_buf.set_len(c.row_len) };
    c.row_buf.reserve_exact(target - c.row_len);
    unsafe { c.row_buf.set_len(0) };
    c.sync_row_capacity();
    0
}
extern "C" fn r_face(c: *mut Ctx, v: *const u64) {
    let c = unsafe { &mut *c };
    let v = unsafe { std::slice::from_raw_parts(v, 3) };
    let id = |k: usize| f64::from_bits(v[k]) as usize;
    c.d.faces.push([id(0), id(1), id(2)]);
}
extern "C" fn r_par(c: *mut Ctx, n: u32, regs: *mut u64) -> i32 {
    let c = unsafe { &mut *c };
    // Rows emitted before the parallel region must precede its ordered chunks.
    if let Err(e) = c.flush() {
        c.err = Some(e);
        return 1;
    }
    let r = unsafe { std::slice::from_raw_parts_mut(regs, c.p.regs.max(1)) };
    let (p, body) = (c.p, c.bodies[n as usize]);
    let base_cells = c.cells;
    let private = &p.par[n as usize].private;
    if base_cells.saturating_add(private.iter().map(|(_, n)| n).sum::<usize>().saturating_mul(rayon::current_num_threads())) > crate::program::MAX_CELLS {
        // Run the same generated body in order if reserving all scratch up front would
        // change which allocation fails. No speculative parallel writes on this path.
        let l = &p.par[n as usize];
        let start = f64::from_bits(r[l.k as usize]);
        let count = f64::from_bits(r[l.count as usize]);
        let iterations = if count > start { (count - start).ceil() as usize } else { 0 };
        for i in 0..iterations {
            r[l.k as usize] = (start + i as f64).to_bits();
            let rc = unsafe { body(r.as_mut_ptr(), c) };
            if rc != 0 { return rc; }
        }
        r[l.k as usize] = (start + iterations as f64).to_bits();
        return 0;
    }
    let allocated: Vec<_> = private.iter().map(|_| std::sync::atomic::AtomicBool::new(false)).collect();
    let mut template = c.tab_vec.clone();
    for &(a, _) in private { template[a as usize] = [0, 0]; }
    // Shared arrays are only written at index=k and never read. Scratch allocations and
    // reads belong to the worker. Shared allocations stay fixed throughout this call.
    let shared_tab = c.tab as usize;
    let array_map = !p.par[n as usize].writes.is_empty();
    let res = p.par_loop(&p.par[n as usize], r, &mut c.d, None, |iterations| {
        let mut cx = Ctx::new(p, &[], if private.is_empty() { 0 } else { p.arrays }, Default::default());
        cx.cells = base_cells;
        if !private.is_empty() { cx.tab_vec.copy_from_slice(&template); }
        else if array_map { cx.tab = shared_tab as *mut [u64; 2]; }
        // Estimate one row per input, but allocate only if Emit actually runs. The
        // cap avoids huge speculative allocations for sparse or variable-output loops.
        cx.row_hint = iterations.clamp(16, 4096);
        cx
    }, |cx, regs, out| {
        cx.d = std::mem::take(out);
        // SAFETY: a body compiled for this program.
        let rc = unsafe { body(regs.as_mut_ptr(), cx) };
        *out = std::mem::take(&mut cx.d);
        status(rc, cx.err.take())
    }, |cx, out| {
        for (i, &(a, _)) in private.iter().enumerate() {
            if !cx.arr[a as usize].is_empty() { allocated[i].store(true, std::sync::atomic::Ordering::Relaxed); }
        }
        cx.flush()?;
        if out.rows.is_empty() {
            std::mem::swap(&mut out.rows, &mut cx.d.rows);
        } else {
            out.rows.append(&mut cx.d.rows);
        }
        Ok(())
    });
    c.sync_row_capacity();
    match res {
        Ok(()) => {
            for (i, &(a, size)) in private.iter().enumerate() {
                if allocated[i].load(std::sync::atomic::Ordering::Relaxed) && r_arr_new(c, a, size as f64) != 0 { return 1; }
            }
            0
        },
        Err(e) => {
            c.err = Some(e);
            1
        }
    }
}

impl<'a, 'b> Gen<'a, 'b> {
    fn emit(b: &'a mut FunctionBuilder<'b>, p: &Program, ty: &'a [Type], start: usize, end: usize, main: bool) -> Result<(), String> {
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let (regs, ctx) = (b.block_params(entry)[0], b.block_params(entry)[1]);
        let vars: Vec<Variable> = ty.iter().map(|&t| b.declare_var(t)).collect();
        let back = b.declare_var(types::I64);
        let fail = b.create_block();
        b.append_block_param(fail, types::I32);
        let steps = b.create_block();
        let done = b.create_block();
        let mut array_meta = vec![None; p.arrays];
        for i in &p.code[start..end] {
            let a = match *i { I::ArrNew(a, _) | I::ArrGet(_, a, _) | I::ArrSet(a, _, _) | I::ArrLen(_, a) => a as usize, _ => continue };
            if array_meta[a].is_none() { array_meta[a] = Some((b.declare_var(ptr()), b.declare_var(types::I64))); }
        }
        // Only single-definition constants in the unconditional entry prefix may
        // replace register-file loads. Values behind branches or loop updates cannot.
        let mut definitions = vec![0usize; p.regs];
        let (mut reads, mut writes) = (HashSet::new(), HashSet::new());
        for i in &p.code {
            reads.clear(); writes.clear(); touch(i, &mut reads, &mut writes);
            for &r in &writes { definitions[r as usize] += 1; }
        }
        let mut constants = vec![None; p.regs];
        for i in &p.code {
            match *i {
                I::Jmp(_) | I::JmpIf0(_, _) => break,
                I::LoadF(r, x) if definitions[r as usize] == 1 => constants[r as usize] = Some(x.to_bits()),
                I::LoadU(r, x) if definitions[r as usize] == 1 => constants[r as usize] = Some(x),
                _ => {}
            }
        }
        for l in &p.par {
            constants[l.k as usize] = None;
            if let Some(stream) = &l.stream { constants[stream.reg as usize] = None; }
        }
        let mut g = Gen { b, ty, vars, regs, ctx, back, fail, steps, array_meta, constants };
        for a in 0..p.arrays {
            if g.array_meta[a].is_some() { g.refresh_array(a as u32); }
        }
        let z = g.b.ins().iconst(types::I64, 0);
        g.b.def_var(back, z);
        // Parallel loops are run by r_par from the main function; their bodies are skipped there.
        let par: HashMap<usize, (usize, &ParLoop)> = if main { p.par.iter().enumerate().map(|(n, l)| (l.top, (n, l))).collect() } else { HashMap::new() };
        let skip = |pc: usize| par.values().any(|(_, l)| pc > l.top && pc < l.exit);
        // Only the registers this function touches become variables. The main function starts
        // from zeroed registers; a loop body reads its inputs from the register file.
        // Only a declared stream register can carry state to the next iteration.
        let (mut rd, mut wr) = (HashSet::new(), HashSet::new());
        for pc in start..end {
            touch(&p.code[pc], &mut rd, &mut wr);
        }
        let mut regs_in: Vec<u32> = if main { vec![] } else { rd.iter().copied().collect() };
        regs_in.sort_unstable();
        for &k in rd.union(&wr) {
            if !regs_in.contains(&k) {
                let z = if g.ty[k as usize] == types::F64 { g.b.ins().f64const(0.0) } else { g.b.ins().iconst(types::I64, 0) };
                g.b.def_var(g.vars[k as usize], z);
            }
        }
        g.load(&regs_in);
        // Graph scope checking prevents locals from escaping the region. Writing every
        // temporary back here used to copy hundreds of bytes per sample unnecessarily.
        let mut regs_out: Vec<u32> = if main { vec![] } else {
            p.par.iter().filter(|l| l.body == start && l.body_end == end)
                .filter_map(|l| l.stream.as_ref().map(|s| s.reg)).collect()
        };
        regs_out.sort_unstable();
        // What each parallel body reads, stored before r_par runs it.
        let par_in: HashMap<usize, Vec<u32>> = par
            .values()
            .map(|&(_, l)| {
                let (mut a, mut w) = (HashSet::new(), HashSet::new());
                for pc in l.body..l.body_end {
                    touch(&p.code[pc], &mut a, &mut w);
                }
                a.extend([l.k, l.count]);
                if let Some(stream) = &l.stream { a.insert(stream.reg); }
                let mut a: Vec<u32> = a.into_iter().collect();
                a.sort_unstable();
                (l.top, a)
            })
            .collect();
        let mut targets = HashSet::new();
        for pc in start..end {
            if skip(pc) {
                continue;
            }
            match p.code[pc] {
                I::Jmp(t) => {
                    targets.insert(t);
                }
                I::JmpIf0(_, t) => {
                    targets.insert(t);
                    targets.insert(pc + 1);
                }
                _ => {}
            }
            if let Some((_, l)) = par.get(&pc) {
                targets.insert(l.exit);
            }
        }
        if targets.iter().any(|&t| t < start || t > end) {
            return Err("jump out of range".into());
        }
        let blocks: HashMap<usize, Block> = targets.iter().map(|&t| (t, if t == end { done } else { g.b.create_block() })).collect();
        let mut open = true;
        for pc in start..end {
            if let Some(&blk) = blocks.get(&pc) {
                if open {
                    g.b.ins().jump(blk, &[]);
                }
                g.b.switch_to_block(blk);
                open = true;
            }
            if !open || skip(pc) {
                continue;
            }
            if let Some(&(n, l)) = par.get(&pc) {
                g.store(&par_in[&pc]);
                let f = g.addr(r_par as *const u8);
                let n = g.b.ins().iconst(types::I32, n as i64);
                let rc = g.call(f, &[ptr(), types::I32, ptr()], Some(types::I32), &[ctx, n, regs]).unwrap();
                g.check(rc);
                let mut changed = vec![l.k];
                if let Some(stream) = &l.stream { changed.push(stream.reg); }
                g.load(&changed);
                g.b.ins().jump(blocks[&l.exit], &[]);
                open = false;
                continue;
            }
            match p.code[pc] {
                I::Jmp(t) => {
                    g.goto(pc, t, &blocks);
                    open = false;
                }
                I::JmpIf0(c, t) => {
                    let c = g.getf(c);
                    let h = g.b.ins().f64const(0.5);
                    let yes = g.b.ins().fcmp(FloatCC::GreaterThan, c, h);
                    if t <= pc {
                        let stay = g.b.create_block();
                        g.b.ins().brif(yes, blocks[&(pc + 1)], &[], stay, &[]);
                        g.b.switch_to_block(stay);
                        g.goto(pc, t, &blocks);
                    } else {
                        g.b.ins().brif(yes, blocks[&(pc + 1)], &[], blocks[&t], &[]);
                    }
                    open = false;
                }
                ref i => g.inst(i),
            }
        }
        if open {
            g.b.ins().jump(done, &[]);
        }
        g.b.switch_to_block(done);
        g.store(&regs_out);
        let z = g.b.ins().iconst(types::I32, 0);
        g.b.ins().return_(&[z]);
        g.b.switch_to_block(fail);
        let rc = g.b.block_params(fail)[0];
        g.b.ins().return_(&[rc]);
        g.b.switch_to_block(steps);
        let two = g.b.ins().iconst(types::I32, 2);
        g.b.ins().return_(&[two]);
        g.b.seal_all_blocks();
        Ok(())
    }
    /// A jump; backward ones count towards the runaway limit.
    fn goto(&mut self, pc: usize, t: usize, blocks: &HashMap<usize, Block>) {
        if t > pc {
            self.b.ins().jump(blocks[&t], &[]);
            return;
        }
        let n = self.b.use_var(self.back);
        let n = self.b.ins().iadd_imm_s(n, 1);
        self.b.def_var(self.back, n);
        let over = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThan, n, MAX_BACK);
        self.b.ins().brif(over, self.steps, &[], blocks[&t], &[]);
    }
    fn check(&mut self, rc: Value) {
        let ok = self.b.create_block();
        self.b.ins().brif(rc, self.fail, &[rc.into()], ok, &[]);
        self.b.switch_to_block(ok);
    }
    fn load(&mut self, rs: &[u32]) {
        for &k in rs {
            let x = if let Some(bits) = self.constants[k as usize] {
                if self.ty[k as usize] == types::F64 { self.b.ins().f64const(f64::from_bits(bits)) } else { self.b.ins().iconst(types::I64, bits as i64) }
            } else { self.b.ins().load(self.ty[k as usize], MemFlagsData::trusted(), self.regs, (k * 8) as i32) };
            self.b.def_var(self.vars[k as usize], x);
        }
    }
    fn store(&mut self, rs: &[u32]) {
        for &k in rs {
            let x = self.b.use_var(self.vars[k as usize]);
            self.b.ins().store(MemFlagsData::trusted(), x, self.regs, (k * 8) as i32);
        }
    }
    fn get(&mut self, r: u32, t: Type) -> Value {
        let v = self.b.use_var(self.vars[r as usize]);
        if self.ty[r as usize] == t {
            v
        } else {
            self.b.ins().bitcast(t, MemFlagsData::new(), v)
        }
    }
    fn getf(&mut self, r: u32) -> Value {
        self.get(r, types::F64)
    }
    fn geti(&mut self, r: u32) -> Value {
        self.get(r, types::I64)
    }
    fn set(&mut self, r: u32, v: Value) {
        let t = self.ty[r as usize];
        let v = if self.b.func.dfg.value_type(v) == t { v } else { self.b.ins().bitcast(t, MemFlagsData::new(), v) };
        self.b.def_var(self.vars[r as usize], v);
    }
    fn addr(&mut self, f: *const u8) -> Value {
        self.b.ins().iconst(ptr(), f as i64)
    }
    fn call(&mut self, f: Value, params: &[Type], ret: Option<Type>, args: &[Value]) -> Option<Value> {
        let mut sig = Signature::new(self.b.func.signature.call_conv);
        sig.params.extend(params.iter().map(|&t| AbiParam::new(t)));
        sig.returns.extend(ret.map(AbiParam::new));
        let s = self.b.import_signature(sig);
        let c = self.b.ins().call_indirect(s, f, args);
        self.b.inst_results(c).first().copied()
    }
    fn rust(&mut self, f: *const u8, args: &[Value]) -> Value {
        let a = self.addr(f);
        self.call(a, &vec![types::F64; args.len()], Some(types::F64), args).unwrap()
    }
    /// x.rem_euclid(y). Whole numbers in [1, 2^53) (random picks, cell indices) take the integer
    /// remainder, which is exactly what the real one gives there; everything else calls Rust.
    fn rem_euclid(&mut self, x: Value, y: Value) -> Value {
        let (one, big) = (self.b.ins().f64const(1.0), self.b.ins().f64const(9007199254740992.0));
        let mut ok = None;
        let mut ints = vec![];
        for v in [x, y] {
            let lo = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, v, one);
            let hi = self.b.ins().fcmp(FloatCC::LessThan, v, big);
            let k = self.b.ins().fcvt_to_uint_sat(types::I64, v);
            let back = self.b.ins().fcvt_from_uint(types::F64, k);
            let whole = self.b.ins().fcmp(FloatCC::Equal, back, v);
            let c = self.b.ins().band(lo, hi);
            let c = self.b.ins().band(c, whole);
            ok = Some(match ok {
                None => c,
                Some(o) => self.b.ins().band(o, c),
            });
            ints.push(k);
        }
        let (fast, slow, join) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
        self.b.append_block_param(join, types::F64);
        self.b.ins().brif(ok.unwrap(), fast, &[], slow, &[]);
        self.b.switch_to_block(fast);
        let q = self.b.ins().urem(ints[0], ints[1]);
        let v = self.b.ins().fcvt_from_uint(types::F64, q);
        self.b.ins().jump(join, &[v.into()]);
        self.b.switch_to_block(slow);
        let v = self.rust(r_mod as *const u8, &[x, y]);
        self.b.ins().jump(join, &[v.into()]);
        self.b.switch_to_block(join);
        self.b.block_params(join)[0]
    }
    /// Address of array `a`'s (pointer, length) entry.
    fn entry(&mut self, a: u32) -> Value {
        let tab = self.b.ins().load(ptr(), MemFlagsData::trusted(), self.ctx, 0);
        self.b.ins().iadd_imm_s(tab, a as i64 * 16)
    }
    fn refresh_array(&mut self, a: u32) {
        let (base_var, len_var) = self.array_meta[a as usize].unwrap();
        let e = self.entry(a);
        let base = self.b.ins().load(ptr(), MemFlagsData::trusted(), e, 0);
        let len = self.b.ins().load(types::I64, MemFlagsData::trusted(), e, 8);
        self.b.def_var(base_var, base);
        self.b.def_var(len_var, len);
    }
    /// Whether real index `i` is a cell of array `a`, and that cell's address.
    fn cell(&mut self, a: u32, i: Value) -> (Value, Value) {
        let (base_var, len_var) = self.array_meta[a as usize].unwrap();
        let base = self.b.use_var(base_var);
        let n = self.b.use_var(len_var);
        let zero = self.b.ins().f64const(0.0);
        let pos = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, i, zero);
        let k = self.b.ins().fcvt_to_uint_sat(types::I64, i);
        let inside = self.b.ins().icmp(IntCC::UnsignedLessThan, k, n);
        let ok = self.b.ins().band(pos, inside);
        let off = self.b.ins().ishl_imm_u(k, 3);
        let at = self.b.ins().iadd(base, off);
        (ok, at)
    }
    fn fcmp(&mut self, x: Value, y: Value, cc: FloatCC) -> Value {
        let c = self.b.ins().fcmp(cc, x, y);
        self.flag(c)
    }
    /// Ordered unequal operands select an existing value exactly. Keep Rust's behavior
    /// for NaNs and equal values (especially +/-0), rather than assuming CPU min/max rules.
    fn minmax(&mut self, x: Value, y: Value, max: bool) -> Value {
        let lt = self.b.ins().fcmp(FloatCC::LessThan, x, y);
        let gt = self.b.ins().fcmp(FloatCC::GreaterThan, x, y);
        let different = self.b.ins().bor(lt, gt);
        let (fast, slow, join) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
        self.b.append_block_param(join, types::F64);
        self.b.ins().brif(different, fast, &[], slow, &[]);
        self.b.switch_to_block(fast);
        let v = self.b.ins().select(if max { gt } else { lt }, x, y);
        self.b.ins().jump(join, &[v.into()]);
        self.b.switch_to_block(slow);
        let v = self.rust(if max { r_max as *const u8 } else { r_min as *const u8 }, &[x, y]);
        self.b.ins().jump(join, &[v.into()]);
        self.b.switch_to_block(join);
        self.b.block_params(join)[0]
    }
    fn flag(&mut self, c: Value) -> Value {
        let (one, zero) = (self.b.ins().f64const(1.0), self.b.ins().f64const(0.0));
        self.b.ins().select(c, one, zero)
    }
    fn slot(&mut self, vals: &[u32]) -> Value {
        let s = self.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, (vals.len() * 8) as u32, 3));
        for (k, &r) in vals.iter().enumerate() {
            let v = self.geti(r);
            self.b.ins().stack_store(ptr(), v, s, (k * 8) as i32);
        }
        self.b.ins().stack_addr(ptr(), s, 0)
    }
    fn inst(&mut self, i: &I) {
        match *i {
            I::LoadF(d, x) => {
                let v = self.b.ins().f64const(x);
                self.set(d, v);
            }
            I::LoadU(d, x) => {
                let v = self.b.ins().iconst(types::I64, x as i64);
                self.set(d, v);
            }
            I::Mov(d, s) => {
                let v = self.get(s, self.ty[d as usize]);
                self.set(d, v);
            }
            I::F1(d, op, a) => {
                let x = self.getf(a);
                let v = match op {
                    F1::Neg => self.b.ins().fneg(x),
                    F1::Abs => self.b.ins().fabs(x),
                    F1::Sqrt => self.b.ins().sqrt(x),
                    F1::Finite | F1::IsInf => {
                        let ax = self.b.ins().fabs(x);
                        let inf = self.b.ins().f64const(f64::INFINITY);
                        let c = self.b.ins().fcmp(if op == F1::Finite { FloatCC::LessThan } else { FloatCC::Equal }, ax, inf);
                        self.flag(c)
                    }
                    F1::IsNan => {
                        let c = self.b.ins().fcmp(FloatCC::Unordered, x, x);
                        self.flag(c)
                    }
                    _ => {
                        let f: extern "C" fn(f64) -> f64 = match op {
                            F1::Sin => r_sin,
                            F1::Cos => r_cos,
                            F1::Tan => r_tan,
                            F1::Asin => r_asin,
                            F1::Acos => r_acos,
                            F1::Atan => r_atan,
                            F1::Sinh => r_sinh,
                            F1::Cosh => r_cosh,
                            F1::Tanh => r_tanh,
                            F1::Exp => r_exp,
                            F1::Ln => r_ln,
                            F1::Log10 => r_log10,
                            F1::Floor => r_floor,
                            F1::Ceil => r_ceil,
                            F1::Fract => r_fract,
                            _ => r_sign,
                        };
                        self.rust(f as *const u8, &[x])
                    }
                };
                self.set(d, v);
            }
            I::F2(d, op, a, c) => {
                let (x, y) = (self.getf(a), self.getf(c));
                let v = match op {
                    F2::Add => self.b.ins().fadd(x, y),
                    F2::Sub => self.b.ins().fsub(x, y),
                    F2::Mul => self.b.ins().fmul(x, y),
                    F2::Div => self.b.ins().fdiv(x, y),
                    F2::Gt => self.fcmp(x, y, FloatCC::GreaterThan),
                    F2::Lt => self.fcmp(x, y, FloatCC::LessThan),
                    F2::Ge => self.fcmp(x, y, FloatCC::GreaterThanOrEqual),
                    F2::Le => self.fcmp(x, y, FloatCC::LessThanOrEqual),
                    F2::Eq => self.fcmp(x, y, FloatCC::Equal),
                    F2::Mod => self.rem_euclid(x, y),
                    F2::Min => self.minmax(x, y, false),
                    F2::Max => self.minmax(x, y, true),
                    _ => {
                        let f: extern "C" fn(f64, f64) -> f64 = match op {
                            F2::Pow => r_pow,
                            F2::Min => r_min,
                            F2::Max => r_max,
                            F2::Atan2 => r_atan2,
                            F2::Hypot => r_hypot,
                            F2::Powi => r_powi,
                            _ => r_totallt,
                        };
                        self.rust(f as *const u8, &[x, y])
                    }
                };
                self.set(d, v);
            }
            I::Clamp(d, a, lo, hi) => {
                let args = [self.getf(a), self.getf(lo), self.getf(hi)];
                let v = self.rust(r_clamp as *const u8, &args);
                self.set(d, v);
            }
            I::Sel(d, c, a, e) => {
                let c = self.getf(c);
                let h = self.b.ins().f64const(0.5);
                let yes = self.b.ins().fcmp(FloatCC::GreaterThan, c, h);
                let t = self.ty[d as usize];
                let (x, y) = (self.get(a, t), self.get(e, t));
                let v = self.b.ins().select(yes, x, y);
                self.set(d, v);
            }
            I::U2(d, op, a, c) => {
                let (x, y) = (self.geti(a), self.geti(c));
                let v = match op {
                    U2::Add => self.b.ins().iadd(x, y),
                    U2::Sub => self.b.ins().isub(x, y),
                    U2::Mul => self.b.ins().imul(x, y),
                    U2::Xor => self.b.ins().bxor(x, y),
                    U2::Shl => self.b.ins().ishl(x, y),
                    U2::Shr => self.b.ins().ushr(x, y),
                    U2::And => self.b.ins().band(x, y),
                    U2::Or => self.b.ins().bor(x, y),
                    U2::Mod => {
                        let zero = self.b.ins().icmp_imm_s(IntCC::Equal, y, 0);
                        let one = self.b.ins().iconst(types::I64, 1);
                        let dv = self.b.ins().select(zero, one, y);
                        let q = self.b.ins().urem(x, dv);
                        let z = self.b.ins().iconst(types::I64, 0);
                        self.b.ins().select(zero, z, q)
                    }
                    U2::Eq | U2::Lt => {
                        let c = self.b.ins().icmp(if op == U2::Eq { IntCC::Equal } else { IntCC::UnsignedLessThan }, x, y);
                        self.flag(c)
                    }
                };
                self.set(d, v);
            }
            I::UToF(d, a) => {
                let x = self.geti(a);
                let v = self.b.ins().fcvt_from_uint(types::F64, x);
                self.set(d, v);
            }
            I::FToU(d, a) => {
                let x = self.getf(a);
                let v = self.b.ins().fcvt_to_uint_sat(types::I64, x);
                self.set(d, v);
            }
            I::Time(d) => {
                let f = self.addr(r_time as *const u8);
                let v = self.call(f, &[], Some(types::F64), &[]).unwrap();
                self.set(d, v);
            }
            I::ArrNew(a, n) => {
                let (f, n) = (self.addr(r_arr_new as *const u8), self.getf(n));
                let a = self.b.ins().iconst(types::I32, a as i64);
                let rc = self.call(f, &[ptr(), types::I32, types::F64], Some(types::I32), &[self.ctx, a, n]).unwrap();
                self.check(rc);
                if let I::ArrNew(array, _) = *i {
                    let (base_var, len_var) = self.array_meta[array as usize].unwrap();
                    let entry = self.entry(array);
                    let base = self.b.ins().load(ptr(), MemFlagsData::trusted(), entry, 0);
                    self.b.def_var(base_var, base);
                    // A successful allocation has exactly Rust's finite-positive,
                    // saturating-truncation length. Keep constant sizes visible to SSA.
                    let abs = self.b.ins().fabs(n);
                    let inf = self.b.ins().f64const(f64::INFINITY);
                    let finite = self.b.ins().fcmp(FloatCC::LessThan, abs, inf);
                    let size = self.b.ins().fcvt_to_uint_sat(types::I64, n);
                    let zero = self.b.ins().iconst(types::I64, 0);
                    let len = self.b.ins().select(finite, size, zero);
                    self.b.def_var(len_var, len);
                }
            }
            // Arrays: index ≥ 0 and in range reads / writes the cell, otherwise NaN / nothing
            // (as program::arr_get / arr_set).
            I::ArrGet(d, a, i) => {
                let i = self.getf(i);
                let (ok, at) = self.cell(a, i);
                let (yes, join) = (self.b.create_block(), self.b.create_block());
                self.b.append_block_param(join, types::I64);
                let nan = self.b.ins().iconst(types::I64, f64::NAN.to_bits() as i64);
                self.b.ins().brif(ok, yes, &[], join, &[nan.into()]);
                self.b.switch_to_block(yes);
                let v = self.b.ins().load(types::I64, MemFlagsData::trusted(), at, 0);
                self.b.ins().jump(join, &[v.into()]);
                self.b.switch_to_block(join);
                let v = self.b.block_params(join)[0];
                self.set(d, v);
            }
            I::ArrSet(a, i, v) => {
                let (i, v) = (self.getf(i), self.geti(v));
                let (ok, at) = self.cell(a, i);
                let (yes, join) = (self.b.create_block(), self.b.create_block());
                self.b.ins().brif(ok, yes, &[], join, &[]);
                self.b.switch_to_block(yes);
                self.b.ins().store(MemFlagsData::trusted(), v, at, 0);
                self.b.ins().jump(join, &[]);
                self.b.switch_to_block(join);
            }
            I::ArrLen(d, a) => {
                let n = self.b.use_var(self.array_meta[a as usize].unwrap().1);
                let v = self.b.ins().fcvt_from_uint(types::F64, n);
                self.set(d, v);
            }
            I::Emit(ref regs) => {
                let len_offset = std::mem::offset_of!(Ctx, row_len) as i32;
                let len = self.b.ins().load(ptr(), MemFlagsData::trusted(), self.ctx, len_offset);
                let cap = self.b.ins().load(ptr(), MemFlagsData::trusted(), self.ctx, std::mem::offset_of!(Ctx, row_cap) as i32);
                let full = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, len, cap);
                let (grow, write) = (self.b.create_block(), self.b.create_block());
                self.b.ins().brif(full, grow, &[], write, &[]);
                self.b.switch_to_block(grow);
                let f = self.addr(r_grow_rows as *const u8);
                let rc = self.call(f, &[ptr()], Some(types::I32), &[self.ctx]).unwrap();
                self.check(rc);
                self.b.ins().jump(write, &[]);
                self.b.switch_to_block(write);
                let base = self.b.ins().load(ptr(), MemFlagsData::trusted(), self.ctx, std::mem::offset_of!(Ctx, rows) as i32);
                let offset = self.b.ins().imul_imm_s(len, std::mem::size_of::<crate::math::Sample>() as i64);
                let row = self.b.ins().iadd(base, offset);
                for (k, &r) in regs[..10].iter().enumerate() {
                    let v = self.geti(r);
                    self.b.ins().store(MemFlagsData::trusted(), v, row, (std::mem::offset_of!(crate::math::Sample, fields) + k * 8) as i32);
                }
                // round().max(0.) as usize, with out-of-range values selecting the
                // exploratory fallback. Truncation plus an exact fractional test
                // avoids x+0.5 rounding errors just below a half-integer.
                let code = self.getf(regs[10]);
                let whole = self.b.ins().fcvt_to_uint_sat(types::I64, code);
                let back = self.b.ins().fcvt_from_uint(types::F64, whole);
                let frac = self.b.ins().fsub(code, back);
                let half = self.b.ins().f64const(0.5);
                let up = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, frac, half);
                let inc = self.b.ins().uextend(types::I64, up);
                let rounded = self.b.ins().iadd(whole, inc);
                let count = crate::nodes::Graph::STATUS.len() as i64;
                let large = self.b.ins().f64const(count as f64);
                let high = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, code, large);
                let outside = self.b.ins().icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, rounded, count);
                let outside = self.b.ins().bor(outside, high);
                let fallback = self.b.ins().iconst(types::I64, count);
                let index = self.b.ins().select(outside, fallback, rounded);
                let table = self.addr(EMIT_STATUS.as_ptr().cast());
                let offset = self.b.ins().imul_imm_s(index, std::mem::size_of::<&str>() as i64);
                let status = self.b.ins().iadd(table, offset);
                for byte in (0..std::mem::size_of::<&str>()).step_by(8) {
                    let word = self.b.ins().load(types::I64, MemFlagsData::trusted(), status, byte as i32);
                    self.b.ins().store(MemFlagsData::trusted(), word, row, (std::mem::offset_of!(crate::math::Sample, status) + byte) as i32);
                }
                let next = self.b.ins().iadd_imm_s(len, 1);
                self.b.ins().store(MemFlagsData::trusted(), next, self.ctx, len_offset);
            }
            I::Face(ref regs) => {
                let p = self.slot(regs);
                let f = self.addr(r_face as *const u8);
                self.call(f, &[ptr(), ptr()], None, &[self.ctx, p]);
            }
            I::Jmp(_) | I::JmpIf0(..) => unreachable!(),
        }
    }
}
/// Registers an instruction reads and writes.
fn touch(i: &I, rd: &mut HashSet<u32>, wr: &mut HashSet<u32>) {
    let (r, w): (&[u32], Option<u32>) = match i {
        I::LoadF(d, _) | I::LoadU(d, _) | I::Time(d) | I::ArrLen(d, _) => (&[], Some(*d)),
        I::Mov(d, s) | I::F1(d, _, s) | I::UToF(d, s) | I::FToU(d, s) => {
            rd.insert(*s);
            (&[], Some(*d))
        }
        I::F2(d, _, a, c) | I::U2(d, _, a, c) => {
            rd.extend([*a, *c]);
            (&[], Some(*d))
        }
        I::Clamp(d, a, b, c) | I::Sel(d, a, b, c) => {
            rd.extend([*a, *b, *c]);
            (&[], Some(*d))
        }
        I::JmpIf0(c, _) | I::ArrNew(_, c) => (std::slice::from_ref(c), None),
        I::ArrGet(d, _, i) => {
            rd.insert(*i);
            (&[], Some(*d))
        }
        I::ArrSet(_, a, b) => {
            rd.extend([*a, *b]);
            (&[], None)
        }
        I::Emit(rs) => (&rs[..], None),
        I::Face(rs) => (&rs[..], None),
        I::Jmp(_) => (&[], None),
    };
    rd.extend(r.iter().copied());
    wr.extend(w);
}
fn ptr() -> Type {
    types::I64
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn emitted_status_rounding_matches_vm_at_every_boundary() {
        let mut values = vec![f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MAX, -f64::MAX, -0.0, 0.0, -0.5, -1.5, 1e-310, 9007199254740992.0];
        for n in 0..=15 {
            let half = n as f64 + 0.5;
            values.extend([n as f64, f64::from_bits(half.to_bits() - 1), half, f64::from_bits(half.to_bits() + 1)]);
        }
        let code = values.iter().flat_map(|&v| [I::LoadF(0, v), I::Emit([0; 11])]).collect();
        let p = Program { code, regs: 1, ..Default::default() };
        let vm = p.vm(None).unwrap();
        let jit = run_now(&p).unwrap().unwrap();
        assert_eq!(vm.rows.len(), jit.rows.len());
        for (a, b) in vm.rows.iter().zip(&jit.rows) {
            assert_eq!(a.status, b.status, "status code {:?}", a.fields[0]);
            assert_eq!(a.fields.map(f64::to_bits), b.fields.map(f64::to_bits));
        }
    }

    #[test]
    fn buffered_emit_preserves_growth_statuses_and_parallel_order() {
        let mut p = Program {
            code: vec![
                I::LoadF(0, -0.0), I::LoadF(1, 300.0), I::LoadF(2, 0.0), I::LoadF(3, 1.0),
                I::Emit([0; 11]), I::F2(4, F2::Lt, 2, 1), I::JmpIf0(4, 10),
                I::Emit([2; 11]), I::F2(2, F2::Add, 2, 3), I::Jmp(5), I::Emit([1; 11]),
            ],
            regs: 5, arrays: 0,
            par: vec![ParLoop { top: 5, body: 7, body_end: 8, exit: 10, k: 2, count: 1, stream: None, writes: vec![], private: vec![] }],
        };
        for parallel in [true, false] {
            if !parallel { p.par.clear(); }
            let vm = p.vm(None).unwrap();
            let jit = run_now(&p).unwrap().unwrap();
            assert_eq!(jit.rows.len(), 302);
            for (a, b) in vm.rows.iter().zip(&jit.rows) {
                assert_eq!(a.fields.map(f64::to_bits), b.fields.map(f64::to_bits));
                assert_eq!(a.status, b.status);
            }
        }
        // The limit must fail before generated code can write a row beyond the buffer.
        let mut c = Ctx::new(&p, &[], 0, Default::default());
        c.row_len = crate::program::MAX_ROWS;
        assert_eq!(r_grow_rows(&mut c), 1);
        assert!(c.err.as_deref().unwrap().contains("too many samples"));
        assert_eq!(c.row_buf.len(), 0);
    }

    #[test]
    fn cache_keys_preserve_float_bits_and_program_changes() {
        let make = |x| Program { code: vec![I::LoadF(0, x)], regs: 1, ..Default::default() };
        assert_ne!(key(&make(0.0)), key(&make(-0.0)));
        let nan = f64::from_bits(0x7ff8_0000_0000_0001);
        assert_eq!(key(&make(nan)), key(&make(nan)));
        assert_ne!(key(&make(nan)), key(&make(f64::from_bits(nan.to_bits() + 1))));
        let mut p = make(1.0);
        let original = key(&p);
        p.code[0] = I::LoadU(0, 1.0f64.to_bits());
        assert_ne!(original, key(&p));
        p = make(1.0);
        p.regs += 1;
        assert_ne!(original, key(&p));
        p = make(1.0);
        p.arrays += 1;
        assert_ne!(original, key(&p));
        p = make(1.0);
        p.par.push(ParLoop { top: 0, body: 1, body_end: 2, exit: 3, k: 0, count: 1, stream: None, writes: vec![], private: vec![] });
        let parallel = key(&p);
        p.par[0].writes.push(0);
        assert_ne!(parallel, key(&p));
        p.par[0].writes.clear();
        p.par[0].private.push((0, 3));
        assert_ne!(parallel, key(&p));
        p.par[0].private[0].1 = 4;
        let resized = key(&p);
        p.par[0].private[0].0 = 1;
        assert_ne!(resized, key(&p));
        p.par[0].private.clear();
        assert_ne!(original, parallel);
        p.par[0].body_end += 1;
        assert_ne!(parallel, key(&p));
        p.par[0].stream = Some(crate::program::StreamCarry { reg: 0, step: crate::stream::Map::Affine { mul: 3, add: 1 } });
        let stream = key(&p);
        assert_ne!(parallel, stream);
        p.par[0].stream.as_mut().unwrap().step = crate::stream::Map::Affine { mul: 3, add: 2 };
        assert_ne!(stream, key(&p));
        let step = key(&p);
        p.par[0].stream.as_mut().unwrap().reg = 1;
        assert_ne!(step, key(&p));
    }

    /// Every operation on awkward values: machine code and VM must give the same bits.
    #[test]
    fn cached_array_metadata_refreshes_across_branches_and_reallocation() {
        let mut code = vec![I::LoadF(0, 2.), I::ArrNew(0, 0), I::LoadF(3, 0.), I::LoadF(4, 71.), I::ArrSet(0, 3, 4), I::ArrNew(1, 0), I::ArrSet(1, 3, 4)];
        for (condition, size) in [(0., 0.), (1., 4.), (1., 4.), (0., 1.), (1., 0.), (1., 3.), (1., 3.), (1., f64::NAN), (1., f64::INFINITY), (1., f64::NEG_INFINITY), (1., -3.7), (1., 3.7)] {
            code.extend([I::LoadF(1, condition), I::LoadF(0, size)]);
            let branch = code.len();
            code.push(I::JmpIf0(1, branch + 2));
            code.push(I::ArrNew(0, 0));
            code.extend([I::ArrLen(2, 0), I::ArrGet(5, 0, 3), I::ArrGet(6, 1, 3), I::Emit([2, 5, 6, 2, 5, 6, 2, 5, 6, 2, 3]), I::ArrSet(0, 3, 4)]);
        }
        let p = Program { code, regs: 7, arrays: 2, ..Default::default() };
        let expected = p.vm(None).unwrap();
        let actual = prepared(&p).unwrap().run(&p).unwrap();
        assert_eq!(actual.rows.len(), expected.rows.len());
        for (a, b) in actual.rows.iter().zip(&expected.rows) { assert_eq!(a.fields.map(f64::to_bits), b.fields.map(f64::to_bits)); }
    }
    #[test]
    fn parallel_constant_inputs_do_not_assume_conditional_loads_executed() {
        for condition in [0., 1.] {
            let p = Program { regs: 7, arrays: 0, code: vec![I::LoadF(0, 8.), I::LoadF(1, condition), I::JmpIf0(1, 4), I::LoadF(2, 42.), I::LoadF(3, 0.), I::F2(4, F2::Lt, 3, 0), I::JmpIf0(4, 11), I::Emit([2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 6]), I::LoadF(5, 1.), I::F2(3, F2::Add, 3, 5), I::Jmp(5)], par: vec![ParLoop { top: 5, body: 7, body_end: 8, exit: 11, k: 3, count: 0, stream: None, writes: vec![], private: vec![] }] };
            let expected = p.vm(None).unwrap();
            let actual = prepared(&p).unwrap().run(&p).unwrap();
            assert_eq!(expected.rows.len(), 8);
            assert_eq!(actual.rows.len(), expected.rows.len());
            for (a, b) in actual.rows.iter().zip(&expected.rows) { assert_eq!(a.fields.map(f64::to_bits), b.fields.map(f64::to_bits)); }
        }
    }
    #[test]
    fn private_scratch_preserves_global_cell_limit_without_large_allocations() {
        let p = Program { regs: 5, arrays: 1, code: vec![I::F2(2, F2::Lt, 0, 1), I::JmpIf0(2, 7), I::LoadF(3, 3.), I::ArrNew(0, 3), I::LoadF(4, 1.), I::F2(0, F2::Add, 0, 4), I::Jmp(0)], par: vec![ParLoop { top: 0, body: 2, body_end: 4, exit: 7, k: 0, count: 1, stream: None, writes: vec![], private: vec![(0, 3)] }] };
        let jit = prepared(&p).unwrap();
        for count in [0., 1.] {
            let mut c = Ctx::new(&p, &jit.bodies, 1, Default::default());
            c.cells = crate::program::MAX_CELLS - 1;
            let mut regs = vec![0; p.regs]; regs[1] = f64::to_bits(count);
            let result = r_par(&mut c, 0, regs.as_mut_ptr());
            assert_eq!(result, if count == 0. { 0 } else { 1 });
            assert!(count == 0. || c.err.unwrap().contains("Arrays are too large"));
            assert!(c.arr[0].is_empty());
        }
    }
    #[test]
    fn minmax_fast_path_preserves_nan_payloads_and_signed_zero() {
        let vals = [0., -0., 1., -1., f64::INFINITY, f64::NEG_INFINITY, f64::from_bits(0x7ff8_0000_0000_0007), f64::from_bits(0xfff8_0000_0000_0009), f64::from_bits(0x7ff0_0000_0000_0001)];
        let mut code = vec![I::LoadF(3, 0.)];
        for x in vals { for y in vals {
            code.extend([I::LoadF(0, x), I::LoadF(1, y), I::F2(2, F2::Min, 0, 1), I::Emit([2, 0, 1, 2, 0, 1, 2, 0, 1, 2, 3]), I::F2(2, F2::Max, 0, 1), I::Emit([2, 0, 1, 2, 0, 1, 2, 0, 1, 2, 3])]);
        } }
        let p = Program { code, regs: 4, ..Default::default() };
        let expected = p.vm(None).unwrap();
        let actual = prepared(&p).unwrap().run(&p).unwrap();
        for (a, b) in actual.rows.iter().zip(&expected.rows) { assert_eq!(a.fields.map(f64::to_bits), b.fields.map(f64::to_bits)); }
    }
    #[test]
    fn every_operation_matches_the_vm_bit_for_bit() {
        let vals = [
            0.0, -0.0, 1.0, -1.0, 0.5, -0.5, 2.0, 3.0, -3.0, 7.0, 1e-310, -1e-310, 1e300, -1e300, 4294967295.0, 9007199254740991.0,
            9007199254740992.0, 1.5e19, 2.5, -2.5, 0.1, 3.7, -7.9, f64::INFINITY, f64::NEG_INFINITY, f64::NAN, f64::MAX, f64::MIN_POSITIVE,
        ];
        let f1 = [
            F1::Neg, F1::Abs, F1::Sqrt, F1::Sin, F1::Cos, F1::Tan, F1::Asin, F1::Acos, F1::Atan, F1::Sinh, F1::Cosh, F1::Tanh, F1::Exp, F1::Ln,
            F1::Log10, F1::Floor, F1::Ceil, F1::Fract, F1::Sign, F1::Finite, F1::IsNan, F1::IsInf,
        ];
        let f2 = [
            F2::Add, F2::Sub, F2::Mul, F2::Div, F2::Pow, F2::Min, F2::Max, F2::Atan2, F2::Hypot, F2::Mod, F2::Powi, F2::Gt, F2::Lt, F2::Ge,
            F2::Le, F2::Eq, F2::TotalLt,
        ];
        let u2 = [U2::Add, U2::Sub, U2::Mul, U2::Xor, U2::Shl, U2::Shr, U2::And, U2::Or, U2::Mod, U2::Eq, U2::Lt];
        let ints = [0u64, 1, 2, 3, 7, 63, 64, 65, u64::MAX, 1 << 63, 6364136223846793005];
        // Registers: 0, 1 inputs, 2 result, 3 status (0), 4 condition.
        let mut code = vec![I::LoadF(3, 0.0)];
        let out = |code: &mut Vec<I>| code.push(I::Emit([2, 0, 1, 2, 2, 2, 2, 2, 2, 2, 3]));
        for &x in &vals {
            code.push(I::LoadF(0, x));
            for op in f1 {
                code.push(I::F1(2, op, 0));
                out(&mut code);
            }
            code.push(I::FToU(2, 0));
            out(&mut code);
            code.push(I::Sel(2, 0, 0, 3));
            out(&mut code);
            for &y in &vals {
                code.push(I::LoadF(1, y));
                for op in f2 {
                    code.push(I::F2(2, op, 0, 1));
                    out(&mut code);
                }
            }
        }
        for &x in &ints {
            code.push(I::LoadU(0, x));
            code.push(I::UToF(2, 0));
            out(&mut code);
            for &y in &ints {
                code.push(I::LoadU(1, y));
                for op in u2 {
                    code.push(I::U2(2, op, 0, 1));
                    out(&mut code);
                }
            }
        }
        // Arrays in and out of range.
        code.extend([I::LoadF(0, 4.0), I::ArrNew(0, 0), I::ArrLen(2, 0)]);
        out(&mut code);
        for &i in &[-1.0, -0.0, 0.0, 1.0, 3.0, 3.9, 4.0, f64::NAN, f64::INFINITY] {
            code.extend([I::LoadF(1, i), I::LoadF(4, i + 10.0), I::ArrSet(0, 1, 4), I::ArrGet(2, 0, 1)]);
            out(&mut code);
        }
        let p = Program { code, regs: 5, arrays: 1, par: vec![] };
        let (vm, jit) = (p.vm(None).unwrap(), run_now(&p).unwrap().unwrap());
        assert_eq!(vm.rows.len(), jit.rows.len());
        for (k, (a, b)) in vm.rows.iter().zip(&jit.rows).enumerate() {
            for f in 0..3 {
                assert_eq!(a.fields[f].to_bits(), b.fields[f].to_bits(), "row {k} field {f}: VM {:e} vs JIT {:e} ({:?})", a.fields[f], b.fields[f], &p.code.iter().filter(|i| !matches!(i, I::Emit(_))).nth(k));
            }
        }
    }
}
