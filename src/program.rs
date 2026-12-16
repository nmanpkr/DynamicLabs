//! Node programs: a Null source's generator is a graph of basic nodes (maths, comparisons,
//! 64-bit integers, Loop / If blocks, arrays, Emit) compiled to FIR, a small register
//! bytecode, and run by the VM below. No node computes a fractal by itself: every fractal is
//! loops, branches and arithmetic wired together. Statements are scheduled from the wires;
//! side effects (arrays, Emit) are ordered by their "after" pins.
use crate::nodes::{expr, Graph, Node, Op};
use std::collections::{HashMap, HashSet};

type R = u32;
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Runner {
    #[default]
    Auto,
    Vm,
    NativeJit,
}
impl Runner {
    pub fn label(self) -> &'static str {
        match self { Self::Auto => "Auto", Self::Vm => "VM", Self::NativeJit => "Native JIT" }
    }
}
#[derive(Clone, Debug, Default)]
pub struct RunTiming {
    pub backend: &'static str,
    pub fir_ms: f64,
    pub compile_ms: Option<f64>,
    pub run_ms: f64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum F1 {
    Neg, Abs, Sqrt, Sin, Cos, Tan, Asin, Acos, Atan, Sinh, Cosh, Tanh, Exp, Ln, Log10, Floor, Ceil, Fract, Sign, Finite, IsNan, IsInf,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum F2 {
    Add, Sub, Mul, Div, Pow, Min, Max, Atan2, Hypot, Mod, Powi, Gt, Lt, Ge, Le, Eq, TotalLt,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum U2 {
    Add, Sub, Mul, Xor, Shl, Shr, And, Or, Mod, Eq, Lt,
}
/// FIR instructions. Registers hold 64 bits: f64 values or u64 integers.
#[derive(Clone, Debug)]
pub enum I {
    LoadF(R, f64),
    LoadU(R, u64),
    Mov(R, R),
    F1(R, F1, R),
    F2(R, F2, R, R),
    Clamp(R, R, R, R),
    Sel(R, R, R, R),
    U2(R, U2, R, R),
    UToF(R, R),
    FToU(R, R),
    Time(R),
    Jmp(usize),
    /// Jump unless the f64 condition is > 0.5.
    JmpIf0(R, usize),
    ArrNew(u32, R),
    ArrGet(R, u32, R),
    ArrSet(u32, R, R),
    ArrLen(R, u32),
    /// The ten sample values and a status code.
    Emit([R; 11]),
    Face([R; 3]),
}
#[derive(Clone, Debug, Default)]
pub struct Program {
    pub code: Vec<I>,
    pub regs: usize,
    pub arrays: usize,
    /// Outer loops with independent iterations, proven disjoint/private memory, or one
    /// integer stream. Chunks retain input order and exact stream seeds.
    pub par: Vec<ParLoop>,
}
#[derive(Clone, Debug)]
pub struct ParLoop {
    pub top: usize,
    pub body: usize,
    pub body_end: usize,
    pub exit: usize,
    pub k: R,
    pub count: R,
    pub stream: Option<StreamCarry>,
    /// Proven array map: every write uses this iteration's index, with no array reads.
    pub writes: Vec<u32>,
    /// Fixed-size scratch arrays whose allocation dominates every access in an
    /// iteration, with no accesses outside their owning conditional region.
    pub private: Vec<(u32, usize)>,
}
#[derive(Clone, Debug)]
pub struct StreamCarry {
    pub reg: R,
    pub step: crate::stream::Map,
}
/// FIR is immutable after compilation. Keep a small cache for repeated generation and
/// animation: the JIT cache alone still forced graph-to-FIR compilation on every run.
static PROGRAM_CACHE: std::sync::Mutex<Vec<(Graph, std::sync::Arc<Program>)>> = std::sync::Mutex::new(Vec::new());

fn same_program_graph(a: &Graph, b: &Graph) -> bool {
    let bits_equal = |x: &[f64], y: &[f64]| x.len() == y.len() && x.iter().zip(y).all(|(x, y)| x.to_bits() == y.to_bits());
    a.links == b.links && a.nodes.len() == b.nodes.len() && a.nodes.iter().zip(&b.nodes).all(|(x, y)| {
        x.id == y.id && x.op == y.op && x.text == y.text && bits_equal(&x.params, &y.params) && bits_equal(&x.defaults, &y.defaults)
    })
}

pub fn cached(g: &Graph) -> Result<std::sync::Arc<Program>, String> {
    if let Ok(cache) = PROGRAM_CACHE.lock() {
        if let Some((_, p)) = cache.iter().find(|(graph, _)| same_program_graph(graph, g)) {
            return Ok(p.clone());
        }
    }
    let p = std::sync::Arc::new(compile(g)?);
    if let Ok(mut cache) = PROGRAM_CACHE.lock() {
        // Another rendering thread may have compiled the same graph concurrently.
        if let Some((_, p)) = cache.iter().find(|(graph, _)| same_program_graph(graph, g)) {
            return Ok(p.clone());
        }
        if cache.len() >= 8 { cache.remove(0); }
        cache.push((g.clone(), p.clone()));
    }
    Ok(p)
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    #[test]
    fn cold_runners_produce_identical_samples_and_report_backend() {
        for (index, runner) in [Runner::Auto, Runner::Vm, Runner::NativeJit].into_iter().enumerate() {
            let p = Program { regs: 101 + index, code: vec![I::LoadF(0, -0.), I::Emit([0; 11])], ..Default::default() };
            let expected = p.vm(None).unwrap();
            let actual = p.run_with(runner).unwrap();
            assert_eq!(actual.rows[0].fields.map(f64::to_bits), expected.rows[0].fields.map(f64::to_bits));
            assert_eq!(actual.rows[0].status, expected.rows[0].status);
            let timing = actual.run_timing.unwrap();
            assert!(timing.run_ms >= 0.);
            if runner == Runner::Vm { assert_eq!(timing.backend, "VM"); assert_eq!(timing.compile_ms, Some(0.)); }
            if runner == Runner::NativeJit { assert_eq!(timing.backend, "Native JIT"); assert!(timing.compile_ms.unwrap() > 0.); }
        }
    }
    #[test]
    fn panel_runner_round_trip_and_legacy_default() {
        let mut view = crate::View::default();
        for runner in [Runner::Auto, Runner::Vm, Runner::NativeJit] {
            view.settings.runner = runner;
            let json = serde_json::to_value(&view).unwrap();
            let loaded: crate::View = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(loaded.settings.runner, runner);
            let mut legacy = json;
            legacy["settings"].as_object_mut().unwrap().remove("runner");
            let loaded: crate::View = serde_json::from_value(legacy).unwrap();
            assert_eq!(loaded.settings.runner, Runner::Auto);
        }
        let mut other = view.clone();
        other.settings.runner = Runner::Vm;
        assert_eq!(view.settings.runner, Runner::NativeJit);
        assert_eq!(other.settings.runner, Runner::Vm);
    }
    #[test]
    fn fir_cache_ignores_layout_but_preserves_bits_and_wiring() {
        let mut g = Graph::default();
        let constant = g.add(Op::Constant, [0.; 2]);
        let emit = g.add(Op::Emit, [0.; 2]);
        g.connect((constant, 0), (emit, 0)).unwrap();
        g.nodes[0].params[0] = 0.0;
        let first = cached(&g).unwrap();
        g.nodes[0].pos = [123., 456.];
        g.nodes[0].size = [100., 200.];
        assert!(std::sync::Arc::ptr_eq(&first, &cached(&g).unwrap()));
        g.nodes[0].params[0] = -0.0;
        let negative = cached(&g).unwrap();
        assert!(!std::sync::Arc::ptr_eq(&first, &negative));
        assert_eq!(negative.vm(None).unwrap().rows[0].fields[0].to_bits(), (-0.0f64).to_bits());
        g.nodes[0].params[0] = f64::from_bits(0x7ff8_0000_0000_0001);
        let nan = cached(&g).unwrap();
        assert!(std::sync::Arc::ptr_eq(&nan, &cached(&g).unwrap()));
        g.nodes[0].params[0] = f64::from_bits(0x7ff8_0000_0000_0002);
        assert!(!std::sync::Arc::ptr_eq(&nan, &cached(&g).unwrap()));
        let before_wiring = cached(&g).unwrap();
        g.links[0].to.1 = 1;
        assert!(!std::sync::Arc::ptr_eq(&before_wiring, &cached(&g).unwrap()));
    }
}

#[cfg(test)]
mod array_map_tests {
    use super::*;
    use crate::programs::B;

    fn graph(count: f64, size: f64) -> (Graph, u32, u32, u32) {
        let mut b = B::default();
        let n = b.k(count);
        let len = b.k(size);
        let a = b.anew("a", len, None);
        let c = b.anew("b", len, Some(a));
        let (s, e) = b.lp("map: after", n, &[c]);
        let val = b.ex("$k*2 - 7", &[("k", (s, 0))]);
        let w = b.aset("a", (s, 0), (val, 0), (s, 1));
        let special = b.k(f64::from_bits(0x7ff8_0000_0000_0007));
        let w2 = b.aset("b", (s, 0), special, w);
        let minus_zero = b.k(-0.);
        let w3 = b.aset("b", (s, 0), minus_zero, w2);
        b.link(w3, (e, 1));
        let dump = b.k(260.);
        let (ds, de) = b.lp("dump: after", dump, &[(e, 0)]);
        let ar = b.aget("a", (ds, 0), (ds, 1));
        let br = b.aget("b", (ds, 0), ar);
        let status = b.k(0.);
        let emitted = b.emit([Some(ar), Some(br), Some((e, 1)), None, None, None, None, None, None, None], status, Some(br), false);
        b.link(emitted, (de, 1));
        (b.g, s, w.0, val)
    }

    fn same(a: &crate::math::Dataset, b: &crate::math::Dataset) {
        assert_eq!((a.rows.len(), &a.faces), (b.rows.len(), &b.faces));
        for (a, b) in a.rows.iter().zip(&b.rows) {
            assert_eq!(a.fields.map(f64::to_bits), b.fields.map(f64::to_bits));
            assert_eq!(a.status, b.status);
        }
    }

    fn private_graph(count: f64, output_array: bool, conditional: Option<bool>) -> Graph {
        let mut b = B::default();
        let count = b.k(count);
        let size = b.k(3.);
        let zero = b.k(0.);
        let init = if output_array { let len = b.k(260.); b.anew("result", len, None) } else { zero };
        let (s, e) = b.lp("private map: after", count, &[init]);
        let (allocation_after, owner_end) = if let Some(never) = conditional {
            let predicate = if never { b.k(0.) } else { (b.ex("lt(mod($k, 3), 1)", &[("k", (s, 0))]), 0) };
            let (start, end) = b.iff("conditional private: after", predicate, &[(s, 1)]);
            ((start, 0), Some(end))
        } else { ((s, 1), None) };
        let scratch = b.anew("scratch", size, Some(allocation_after));
        let (inner, end) = b.lp("local fill: after", size, &[scratch]);
        let v = b.ex("$outer*3 + $inner", &[("outer", (s, 0)), ("inner", (inner, 0))]);
        let write = b.aset("scratch", (inner, 0), (v, 0), (inner, 1));
        b.link(write, (end, 1));
        let index = b.k(2.);
        let read = b.aget("scratch", index, (end, 0));
        if output_array {
            let write = b.aset("result", (s, 0), read, read);
            if let Some(end) = owner_end {
                b.link(write, (end, 0));
                let done = b.ex("set $gate = $after\n0", &[("after", (end, 0))]);
                b.link((done, 0), (e, 1));
            } else { b.link(write, (e, 1)); }
            let len = b.k(260.);
            let (ds, de) = b.lp("dump private map: after", len, &[(e, 0)]);
            let value = b.aget("result", (ds, 0), (ds, 1));
            let out = b.emit([Some(value), None, None, None, None, None, None, None, None, None], zero, Some(value), false);
            b.link(out, (de, 1));
        } else {
            let out = b.emit([Some(read), Some((s, 0)), None, None, None, None, None, None, None, None], zero, Some(read), false);
            let out = if let Some(end) = owner_end { b.link(out, (end, 0)); (end, 0) } else { out };
            let done = b.ex("set $gate = $after\n0", &[("after", out)]);
            b.link((done, 0), (e, 1));
        }
        b.g
    }

    #[test]
    fn private_arrays_match_serial_with_nested_loops_outputs_and_shared_writes() {
        for count in [0., 1., 257.] { for array in [false, true] {
            let p = compile(&private_graph(count, array, None)).unwrap();
            assert!(p.par.iter().any(|p| p.private.len() == 1));
            let mut serial = p.clone(); serial.par.clear();
            let expected = serial.vm(None).unwrap();
            let jit = crate::jit::prepared(&p).unwrap();
            for threads in [1, 2, 4] {
                rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
                    same(&expected, &p.vm(None).unwrap());
                    same(&expected, &jit.run(&p).unwrap());
                });
            }
        } }
    }
    #[test]
    fn escaped_private_storage_and_dynamic_allocations_stay_serial() {
        let mut g = private_graph(5., true, None);
        let dump = g.nodes.iter().find(|n| n.op == Op::ArrayGet && n.text == "result").unwrap().id;
        g.nodes.iter_mut().find(|n| n.id == dump).unwrap().text = "scratch".into();
        assert!(compile(&g).unwrap().par.iter().all(|p| p.private.is_empty()));
        let mut g = private_graph(5., true, None);
        let allocation = g.nodes.iter().find(|n| n.op == Op::ArrayNew && n.text == "scratch").unwrap().id;
        let count = g.add(Op::Expression, [0.; 2]);
        g.nodes.last_mut().unwrap().text = "1 + 2".into();
        g.links.iter_mut().find(|l| l.to == (allocation, 0)).unwrap().from = (count, 0);
        assert!(compile(&g).unwrap().par.iter().all(|p| p.private.is_empty()));
    }
    #[test]
    fn conditional_scratch_is_private_and_only_counts_executed_allocations() {
        for count in [0., 257.] { for never in [false, true] { for output_array in [false, true] {
            let p = compile(&private_graph(count, output_array, Some(never))).unwrap();
            let l = p.par.iter().find(|l| !l.private.is_empty()).unwrap();
            let mut serial = p.clone(); serial.par.clear();
            let expected = serial.vm(None).unwrap();
            let jit = crate::jit::prepared(&p).unwrap();
            for threads in [1, 2, 4] {
                rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
                    same(&expected, &p.vm(None).unwrap()); same(&expected, &jit.run(&p).unwrap());
                });
            }
            let mut regs = vec![0; p.regs.max(1)]; let mut arr = vec![vec![]; p.arrays];
            let (mut cells, mut steps) = (0, 0); let mut d = Default::default();
            p.exec(&mut regs, &mut arr, &mut cells, &mut d, 0, l.top, &mut steps, false, None).unwrap();
            let base = cells;
            p.run_parallel(l, &mut regs, &mut arr, &mut cells, &mut d, None).unwrap();
            assert_eq!(cells, base + if count > 0. && !never { 3 } else { 0 });
        } } }
    }
    #[test]
    fn private_scratch_preserves_vm_cell_limit_without_large_allocations() {
        let p = Program { regs: 5, arrays: 1, code: vec![I::F2(2, F2::Lt, 0, 1), I::JmpIf0(2, 7), I::LoadF(3, 3.), I::ArrNew(0, 3), I::LoadF(4, 1.), I::F2(0, F2::Add, 0, 4), I::Jmp(0)], par: vec![ParLoop { top: 0, body: 2, body_end: 4, exit: 7, k: 0, count: 1, stream: None, writes: vec![], private: vec![(0, 3)] }] };
        for count in [0., 1.] {
            let mut regs = vec![0; p.regs]; regs[1] = f64::to_bits(count);
            let mut arr = vec![vec![]]; let mut cells = MAX_CELLS - 1;
            let result = p.run_parallel(&p.par[0], &mut regs, &mut arr, &mut cells, &mut Default::default(), None);
            assert_eq!(result.is_ok(), count == 0.);
            assert!(count == 0. || result.unwrap_err().contains("Arrays are too large"));
            assert!(arr[0].is_empty());
        }
    }

    #[test]
    fn disjoint_array_maps_match_serial_vm_and_jit_with_bounds_and_threads() {
        for (count, size) in [(0., 0.), (1., 0.), (257., 7.), (257., 300.), (2.5, 3.)] {
            let (g, _, _, _) = graph(count, size);
            let p = compile(&g).unwrap();
            assert_eq!(p.par.iter().filter(|l| !l.writes.is_empty()).count(), 1);
            let mut serial = p.clone();
            serial.par.clear();
            let expected = serial.vm(None).unwrap();
            let jit = crate::jit::prepared(&p).unwrap();
            for threads in [1, 2, 4] {
                rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
                    same(&expected, &p.vm(None).unwrap());
                    same(&expected, &jit.run(&p).unwrap());
                });
            }
        }
    }

    #[test]
    fn dependent_or_unbounded_array_maps_stay_serial() {
        let (g, s, store, val) = graph(257., 300.);
        let rejects = |g: &Graph, label| assert!(compile(g).unwrap().par.iter().all(|l| l.writes.is_empty()), "{label}");
        let mut shifted = g.clone();
        shifted.links.iter_mut().find(|l| l.to == (store, 0)).unwrap().from = (val, 0);
        rejects(&shifted, "nonidentity index");
        let mut reads = g.clone();
        let read = reads.add(Op::ArrayGet, [0.; 2]);
        reads.nodes.last_mut().unwrap().text = "a".into();
        reads.connect((s, 0), (read, 0)).unwrap();
        reads.connect((s, 1), (read, 1)).unwrap();
        reads.links.iter_mut().find(|l| l.to == (store, 1)).unwrap().from = (read, 0);
        rejects(&reads, "array reads");
        let mut time = g.clone();
        let t = time.add(Op::Time, [0.; 2]);
        time.links.iter_mut().find(|l| l.to == (store, 1)).unwrap().from = (t, 0);
        // Time has no dependencies and is scheduled once outside the loop, so it is
        // an invariant input rather than a per-iteration observation.
        assert!(compile(&time).unwrap().par.iter().any(|l| !l.writes.is_empty()));
        let mut dynamic = g.clone();
        let count = dynamic.add(Op::Expression, [0.; 2]);
        dynamic.nodes.last_mut().unwrap().text = "128 + 129".into();
        dynamic.links.iter_mut().find(|l| l.to == (s, 0)).unwrap().from = (count, 0);
        rejects(&dynamic, "unproven dynamic count");
        rejects(&graph(MAX_ROWS as f64, 3.).0, "write-log bound");
    }
}

fn f(b: u64) -> f64 {
    f64::from_bits(b)
}
fn b(x: f64) -> u64 {
    x.to_bits()
}
/// Run limits: instructions, samples, array cells.
const MAX_STEPS: u64 = 40_000_000_000;
const TOO_LONG: &str = "The program ran too long (stopped after 40 billion steps)";
/// The VM stops with this when machine code for the program is ready.
const SWITCH: &str = "(switch to machine code)";
pub(crate) const MAX_ROWS: usize = 4_000_000;
pub(crate) const MAX_CELLS: usize = 400_000_000;
impl Program {
    pub fn run(&self) -> Result<crate::math::Dataset, String> {
        self.run_with(Runner::Auto)
    }
    pub fn run_with(&self, runner: Runner) -> Result<crate::math::Dataset, String> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let timed = |result: Result<crate::math::Dataset, String>, backend, compile_ms, run_ms| {
            result.map(|mut d| { d.run_timing = Some(RunTiming { backend, compile_ms, run_ms, fir_ms: 0. }); d })
        };
        let start = std::time::Instant::now();
        if runner == Runner::Vm {
            return timed(self.vm(None), "VM", Some(0.), start.elapsed().as_secs_f64() * 1000.);
        }
        if let Some(d) = crate::jit::run_cached(self) {
            return timed(faces_ok(d?), "Native JIT (cached)", Some(0.), start.elapsed().as_secs_f64() * 1000.);
        }
        if runner == Runner::NativeJit {
            let jit = crate::jit::prepared(self).map_err(|e| format!("Native JIT compilation failed: {e}"))?;
            let compile_ms = start.elapsed().as_secs_f64() * 1000.;
            let run = std::time::Instant::now();
            let d = jit.run(self);
            return timed(faces_ok(d?), "Native JIT", Some(compile_ms), run.elapsed().as_secs_f64() * 1000.);
        }
        // Compile in the background while the VM runs: small jobs finish in the VM before the
        // machine code is ready (which is then cached for next time); bigger ones switch over.
        let ready = std::sync::Arc::new(AtomicBool::new(false));
        let (p, flag) = (self.clone(), ready.clone());
        let compiling = std::thread::spawn(move || {
            let start = std::time::Instant::now();
            let compiled = crate::jit::prepared(&p);
            flag.store(true, Ordering::Relaxed);
            (start.elapsed().as_secs_f64() * 1000., compiled)
        });
        match self.vm(Some(&ready)) {
            Err(e) if e == SWITCH => {}
            d => {
                let run_ms = start.elapsed().as_secs_f64() * 1000.;
                let compile_ms = if compiling.is_finished() { compiling.join().ok().map(|(ms, _)| ms) } else { None };
                return timed(d, "VM (Auto)", compile_ms, run_ms);
            }
        }
        let vm_ms = start.elapsed().as_secs_f64() * 1000.;
        let compiled = compiling.join().ok();
        let compile_ms = compiled.as_ref().map(|(ms, _)| *ms);
        let run = std::time::Instant::now();
        match compiled.and_then(|(_, result)| result.ok()) {
            Some(jit) => timed(faces_ok(jit.run(self)?), "Native JIT (Auto)", compile_ms, vm_ms + run.elapsed().as_secs_f64() * 1000.),
            None => timed(self.vm(None), "VM (JIT unavailable)", compile_ms, vm_ms + run.elapsed().as_secs_f64() * 1000.),
        }
    }
    /// The bytecode VM; it gives way (SWITCH) once `stop` is set.
    pub fn vm(&self, stop: Option<&std::sync::atomic::AtomicBool>) -> Result<crate::math::Dataset, String> {
        let mut r = vec![0u64; self.regs.max(1)];
        let mut arr: Vec<Vec<u64>> = vec![vec![]; self.arrays];
        let mut cells = 0usize;
        let mut d = crate::math::Dataset::default();
        let mut steps = 0;
        self.exec(&mut r, &mut arr, &mut cells, &mut d, 0, self.code.len(), &mut steps, true, stop)?;
        faces_ok(d)
    }
    fn run_parallel(&self, p: &ParLoop, r: &mut [u64], arr: &mut [Vec<u64>], cells: &mut usize, d: &mut crate::math::Dataset, stop: Option<&std::sync::atomic::AtomicBool>) -> Result<(), String> {
        let base_cells = *cells;
        if base_cells.saturating_add(p.private.iter().map(|(_, n)| n).sum::<usize>().saturating_mul(rayon::current_num_threads())) > MAX_CELLS {
            // Preserve the original allocation/error order when global live memory is
            // too close to the limit to reserve all private arrays up front.
            let mut steps = 0;
            return self.exec(r, arr, cells, d, p.top, p.exit, &mut steps, false, stop);
        }
        let allocated: Vec<_> = p.private.iter().map(|_| std::sync::atomic::AtomicBool::new(false)).collect();
        let record = |local: &[Vec<u64>]| {
            for (i, &(a, _)) in p.private.iter().enumerate() {
                if !local[a as usize].is_empty() { allocated[i].store(true, std::sync::atomic::Ordering::Relaxed); }
            }
        };
        if !p.writes.is_empty() {
            // Collect private writes, then apply in serial order. Replacing one instruction
            // with one instruction preserves all jump targets and every stored value's bits.
            let mut mapped = self.clone();
            let mut regs = r.to_vec();
            let mut tags = HashMap::new();
            for &a in &p.writes {
                tags.insert(a, regs.len() as R);
                regs.push(b(a as f64));
            }
            mapped.regs = regs.len();
            for pc in p.body..p.body_end {
                if let I::ArrSet(a, i, v) = mapped.code[pc] && p.writes.contains(&a) {
                    let tag = tags[&a];
                    mapped.code[pc] = I::Emit([i, v, tag, tag, tag, tag, tag, tag, tag, tag, tag]);
                }
            }
            let mut writes = crate::math::Dataset::default();
            mapped.par_loop(p, &mut regs, &mut writes, stop, |_| (vec![vec![]; self.arrays], base_cells), |(local, cells), regs, out| {
                let mut steps = 0;
                mapped.exec(regs, local, cells, out, p.body, p.body_end, &mut steps, false, stop)
            }, |(local, _), _| { record(local); Ok(()) })?;
            for (i, &(a, size)) in p.private.iter().enumerate() {
                if allocated[i].load(std::sync::atomic::Ordering::Relaxed) { arr_new(arr, cells, a, size as f64)?; }
            }
            for row in writes.rows { arr_set(arr, row.fields[2] as u32, row.fields[0], row.fields[1].to_bits()); }
            r.copy_from_slice(&regs[..r.len()]);
            return Ok(());
        }
        self.par_loop(p, r, d, stop, |_| (vec![vec![]; self.arrays], base_cells), |(arr, cells), regs, out| {
            let mut steps = 0;
            self.exec(regs, arr, cells, out, p.body, p.body_end, &mut steps, false, stop)
        }, |(local, _), _| { record(local); Ok(()) })?;
        for (i, &(a, size)) in p.private.iter().enumerate() {
            if allocated[i].load(std::sync::atomic::Ordering::Relaxed) { arr_new(arr, cells, a, size as f64)?; }
        }
        Ok(())
    }
    /// One independent outer loop on all cores (chunks in order); `body` runs one iteration.
    /// Each chunk owns its execution state, avoiding per-sample context allocations.
    pub fn par_loop<T>(&self, p: &ParLoop, r: &mut [u64], d: &mut crate::math::Dataset, stop: Option<&std::sync::atomic::AtomicBool>, init: impl Fn(usize) -> T + Sync, body: impl Fn(&mut T, &mut [u64], &mut crate::math::Dataset) -> Result<(), String> + Sync, finish: impl Fn(&mut T, &mut crate::math::Dataset) -> Result<(), String> + Sync) -> Result<(), String> {
        use rayon::prelude::*;
        let count = f(r[p.count as usize]);
        let start = f(r[p.k as usize]);
        let n = if count > start { (count - start).ceil() as usize } else { 0 };
        let chunk = (n / (rayon::current_num_threads() * 8)).max(1);
        let stream = p.stream.as_ref().map(|s| (s.reg, r[s.reg as usize], s.step.powers(n as u64)));
        let parts: Vec<Result<crate::math::Dataset, String>> = (0..n.div_ceil(chunk))
            .into_par_iter()
            .map(|c| {
                let mut regs = r.to_vec();
                let mut out = crate::math::Dataset::default();
                let mut state = init(((c + 1) * chunk).min(n) - c * chunk);
                if let Some((reg, seed, powers)) = &stream {
                    regs[*reg as usize] = crate::stream::Map::advance(powers, *seed, (c * chunk) as u64);
                }
                for it in c * chunk..((c + 1) * chunk).min(n) {
                    if stop.is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed)) {
                        return Err(SWITCH.into());
                    }
                    regs[p.k as usize] = b(start + it as f64);
                    body(&mut state, &mut regs, &mut out)?;
                }
                finish(&mut state, &mut out)?;
                Ok(out)
            })
            .collect();
        // Preserve ordered error handling. Only pre-reserve when every part succeeded
        // and the combined output fits the existing global row limit.
        let total = parts.iter().try_fold(0usize, |n, part| part.as_ref().ok().and_then(|p| n.checked_add(p.rows.len())));
        if let Some(total) = total.filter(|&n| n <= MAX_ROWS.saturating_sub(d.rows.len())) {
            d.rows.reserve(total);
        }
        for part in parts {
            let part = part?;
            if d.rows.len() + part.rows.len() > MAX_ROWS {
                return Err("The program emitted too many samples (at most 4 000 000)".into());
            }
            d.rows.extend(part.rows);
        }
        r[p.k as usize] = b(start + n as f64);
        if let Some((reg, seed, powers)) = &stream {
            r[*reg as usize] = crate::stream::Map::advance(powers, *seed, n as u64);
        }
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn exec(&self, r: &mut [u64], arr: &mut [Vec<u64>], cells: &mut usize, d: &mut crate::math::Dataset, start: usize, end: usize, steps: &mut u64, top: bool, stop: Option<&std::sync::atomic::AtomicBool>) -> Result<(), String> {
        let mut pc = start;
        while pc < end {
            if top {
                if let Some(p) = self.par.iter().find(|p| p.top == pc) {
                    self.run_parallel(p, r, arr, cells, d, stop)?;
                    pc = p.exit;
                    continue;
                }
            }
            *steps += 1;
            if *steps & 0xffff == 0 && stop.is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed)) {
                return Err(SWITCH.into());
            }
            if *steps > MAX_STEPS {
                return Err(TOO_LONG.into());
            }
            let mut next = pc + 1;
            match &self.code[pc] {
                I::LoadF(d, x) => r[*d as usize] = b(*x),
                I::LoadU(d, x) => r[*d as usize] = *x,
                I::Mov(d, s) => r[*d as usize] = r[*s as usize],
                I::F1(d, op, a) => {
                    let x = f(r[*a as usize]);
                    r[*d as usize] = b(match op {
                        F1::Neg => -x,
                        F1::Abs => x.abs(),
                        F1::Sqrt => x.sqrt(),
                        F1::Sin => x.sin(),
                        F1::Cos => x.cos(),
                        F1::Tan => x.tan(),
                        F1::Asin => x.asin(),
                        F1::Acos => x.acos(),
                        F1::Atan => x.atan(),
                        F1::Sinh => x.sinh(),
                        F1::Cosh => x.cosh(),
                        F1::Tanh => x.tanh(),
                        F1::Exp => x.exp(),
                        F1::Ln => x.ln(),
                        F1::Log10 => x.log10(),
                        F1::Floor => x.floor(),
                        F1::Ceil => x.ceil(),
                        F1::Fract => x - x.floor(),
                        F1::Sign => if x == 0. { 0. } else { x.signum() },
                        F1::Finite => f64::from(u8::from(x.is_finite())),
                        F1::IsNan => f64::from(u8::from(x.is_nan())),
                        F1::IsInf => f64::from(u8::from(x.is_infinite())),
                    });
                }
                I::F2(d, op, a, c) => {
                    let (x, y) = (f(r[*a as usize]), f(r[*c as usize]));
                    let t = |c: bool| f64::from(u8::from(c));
                    r[*d as usize] = b(match op {
                        F2::Add => x + y,
                        F2::Sub => x - y,
                        F2::Mul => x * y,
                        F2::Div => x / y,
                        F2::Pow => x.powf(y),
                        F2::Min => x.min(y),
                        F2::Max => x.max(y),
                        F2::Atan2 => x.atan2(y),
                        F2::Hypot => x.hypot(y),
                        F2::Mod => x.rem_euclid(y),
                        F2::Powi => x.powi(y as i32),
                        F2::Gt => t(x > y),
                        F2::Lt => t(x < y),
                        F2::Ge => t(x >= y),
                        F2::Le => t(x <= y),
                        F2::Eq => t(x == y),
                        F2::TotalLt => t(x.total_cmp(&y).is_lt()),
                    });
                }
                I::Clamp(d, a, lo, hi) => r[*d as usize] = b(clamp(f(r[*a as usize]), f(r[*lo as usize]), f(r[*hi as usize]))),
                I::Sel(d, c, a, e) => r[*d as usize] = if f(r[*c as usize]) > 0.5 { r[*a as usize] } else { r[*e as usize] },
                I::U2(d, op, a, c) => {
                    let (x, y) = (r[*a as usize], r[*c as usize]);
                    r[*d as usize] = match op {
                        U2::Add => x.wrapping_add(y),
                        U2::Sub => x.wrapping_sub(y),
                        U2::Mul => x.wrapping_mul(y),
                        U2::Xor => x ^ y,
                        U2::Shl => x.wrapping_shl(y as u32),
                        U2::Shr => x.wrapping_shr(y as u32),
                        U2::And => x & y,
                        U2::Or => x | y,
                        U2::Mod => if y == 0 { 0 } else { x % y },
                        U2::Eq => b(f64::from(u8::from(x == y))),
                        U2::Lt => b(f64::from(u8::from(x < y))),
                    };
                }
                I::UToF(d, a) => r[*d as usize] = b(r[*a as usize] as f64),
                I::FToU(d, a) => r[*d as usize] = f(r[*a as usize]) as u64,
                I::Time(d) => r[*d as usize] = b(crate::nodes::time()),
                I::Jmp(t) => next = *t,
                I::JmpIf0(c, t) => {
                    if !(f(r[*c as usize]) > 0.5) {
                        next = *t;
                    }
                }
                I::ArrNew(a, n) => arr_new(arr, cells, *a, f(r[*n as usize]))?,
                I::ArrGet(d, a, i) => r[*d as usize] = arr_get(arr, *a, f(r[*i as usize])),
                I::ArrSet(a, i, v) => arr_set(arr, *a, f(r[*i as usize]), r[*v as usize]),
                I::ArrLen(d, a) => r[*d as usize] = b(arr[*a as usize].len() as f64),
                I::Emit(regs) => emit(d, |k| r[regs[k] as usize])?,
                I::Face(regs) => {
                    let id = |k: usize| f(r[regs[k] as usize]) as usize;
                    d.faces.push([id(0), id(1), id(2)]);
                }
            }
            pc = next;
        }
        Ok(())
    }
}
fn faces_ok(d: crate::math::Dataset) -> Result<crate::math::Dataset, String> {
    if d.faces.iter().any(|t| t.iter().any(|&i| i >= d.rows.len())) {
        return Err("A triangle refers to a sample that was not emitted".into());
    }
    Ok(d)
}
/// Clamp; NaN when the bounds are reversed or NaN (instead of panicking).
pub fn clamp(x: f64, lo: f64, hi: f64) -> f64 {
    if lo <= hi { x.clamp(lo, hi) } else { f64::NAN }
}
pub fn arr_new(arr: &mut [Vec<u64>], cells: &mut usize, a: u32, n: f64) -> Result<(), String> {
    let n = if n.is_finite() && n > 0. { n as usize } else { 0 };
    *cells = *cells - arr[a as usize].len() + n;
    if *cells > MAX_CELLS {
        return Err("Arrays are too large (at most 400 million cells in all)".into());
    }
    if arr[a as usize].len() == n {
        arr[a as usize].fill(0);
    } else {
        arr[a as usize] = vec![0; n];
    }
    Ok(())
}
pub fn arr_get(arr: &[Vec<u64>], a: u32, i: f64) -> u64 {
    if i >= 0. { arr[a as usize].get(i as usize).copied().unwrap_or(b(f64::NAN)) } else { b(f64::NAN) }
}
pub fn arr_set(arr: &mut [Vec<u64>], a: u32, i: f64, v: u64) {
    if i >= 0. {
        if let Some(c) = arr[a as usize].get_mut(i as usize) {
            *c = v;
        }
    }
}
/// One sample: ten values and a status code, read through `v`.
pub fn emit(d: &mut crate::math::Dataset, v: impl Fn(usize) -> u64) -> Result<(), String> {
    if d.rows.len() >= MAX_ROWS {
        return Err("The program emitted too many samples (at most 4 000 000)".into());
    }
    let status = Graph::STATUS.get(f(v(10)).round().max(0.) as usize).copied().unwrap_or("exploratory");
    d.rows.push(crate::math::Sample { fields: std::array::from_fn(|k| f(v(k))), status });
    Ok(())
}

/// Nodes that may appear in a program (generators). Whole-dataset statistics and Field
/// reads have no meaning before samples exist.
pub fn program_op(op: Op) -> bool {
    use Op::*;
    matches!(
        op,
        Constant | Add | Sub | Mul | Div | Pow | Min | Max | Mod | Atan2 | Hypot | Neg | Abs | Sin | Cos | Tan | Tanh | Exp | Ln | Sqrt | Floor | Fract | Sign | Mix | Clamp
            | CMul | CDiv | ToPolar | FromPolar | Expression | Var | Get | Reroute | Time | LoopStart | LoopEnd | IfStart | IfEnd | Compare | Select | Logic | IntConst
            | IntOp | IntToFloat | FloatToInt | ArrayNew | ArrayGet | ArraySet | ArrayLen | Emit | EmitFace
    )
}
/// The program part of a graph: every side-effect node (arrays, Emit) and what it depends on.
pub fn is_program(g: &Graph) -> bool {
    g.nodes.iter().any(|n| matches!(n.op, Op::Emit | Op::EmitFace))
}
/// The program's nodes as their own graph (positions zeroed, so layout edits do not count
/// as changes).
pub fn program_part(g: &Graph) -> Graph {
    let mut need: Vec<u32> = g.nodes.iter().filter(|n| matches!(n.op, Op::Emit | Op::EmitFace | Op::ArraySet | Op::ArrayNew)).map(|n| n.id).collect();
    let mut k = 0;
    while k < need.len() {
        if let Some(n) = g.node(need[k]) {
            let mut deps = dependencies(g, n);
            if matches!(n.op, Op::LoopStart | Op::IfStart | Op::LoopEnd | Op::IfEnd) {
                let name = n.loop_decl().0;
                deps.extend(g.nodes.iter().filter(|m| matches!(m.op, Op::LoopStart | Op::IfStart | Op::LoopEnd | Op::IfEnd) && m.loop_decl().0 == name).map(|m| m.id));
            }
            for d in deps {
                if !need.contains(&d) {
                    need.push(d);
                }
            }
        }
        k += 1;
    }
    let mut p = Graph { enabled: true, ..Default::default() };
    p.nodes = g.nodes.iter().filter(|n| need.contains(&n.id)).cloned().map(|mut n| { n.pos = [0.; 2]; n.size = [0.; 2]; n }).collect();
    p.links = g.links.iter().filter(|l| need.contains(&l.from.0) && need.contains(&l.to.0)).copied().collect();
    p
}
struct Region {
    start: u32,
    end: u32,
    members: HashSet<u32>,
    parent: Option<usize>,
    depth: usize,
}
struct Cx<'a> {
    g: &'a Graph,
    code: Vec<I>,
    regs: u32,
    out: HashMap<(u32, usize), R>,
    arrays: HashMap<String, u32>,
    regions: Vec<Region>,
    region_of: HashMap<u32, Option<usize>>,
    done: HashSet<u32>,
    par: Vec<ParLoop>,
}
impl Cx<'_> {
    fn reg(&mut self) -> R {
        self.regs += 1;
        self.regs - 1
    }
    fn konst(&mut self, x: f64) -> R {
        let r = self.reg();
        self.code.push(I::LoadF(r, x));
        r
    }
    /// The register holding input `port` of `n` (its wire, or the typed default).
    fn input(&mut self, n: &Node, port: usize) -> Option<R> {
        self.g.links.iter().find(|l| l.to == (n.id, port)).map(|l| *self.out.get(&l.from).unwrap_or_else(|| panic!("FIR: input of node {} port {port} not ready", n.id)))
    }
    fn input_or(&mut self, n: &Node, port: usize) -> R {
        match self.input(n, port) {
            Some(r) => r,
            None => {
                let v = n.defaults.get(port).copied().unwrap_or(0.);
                self.konst(v)
            }
        }
    }
    fn array(&mut self, name: &str) -> u32 {
        let k = self.arrays.len() as u32;
        *self.arrays.entry(name.trim().to_ascii_lowercase()).or_insert(k)
    }
}
fn dependencies(g: &Graph, n: &Node) -> Vec<u32> {
    let mut v: Vec<u32> = g.links.iter().filter(|l| l.to.0 == n.id).map(|l| l.from.0).collect();
    let names: Vec<String> = match n.op {
        Op::Get => vec![n.text.clone()],
        Op::Expression => expr::global_vars(&n.text),
        _ => vec![],
    };
    for name in names {
        if let Some((src, _)) = g.var_source(&name) {
            v.push(src);
        }
    }
    v
}
/// Compile the program part of a graph to FIR.
pub fn compile(g: &Graph) -> Result<Program, String> {
    // The nodes the program needs: side effects and everything they depend on.
    let mut need: Vec<u32> = g.nodes.iter().filter(|n| matches!(n.op, Op::Emit | Op::EmitFace | Op::ArraySet | Op::ArrayNew)).map(|n| n.id).collect();
    if need.is_empty() {
        return Err("A program needs an Emit sample node".into());
    }
    let mut k = 0;
    while k < need.len() {
        let n = g.node(need[k]).ok_or("missing node")?;
        let mut deps = dependencies(g, n);
        // A loop's end is reached through its start, and vice versa.
        if matches!(n.op, Op::LoopStart | Op::IfStart | Op::LoopEnd | Op::IfEnd) {
            let name = n.loop_decl().0;
            let want = match n.op {
                Op::LoopStart => Op::LoopEnd,
                Op::LoopEnd => Op::LoopStart,
                Op::IfStart => Op::IfEnd,
                _ => Op::IfStart,
            };
            match g.nodes.iter().find(|m| m.op == want && m.loop_decl().0 == name) {
                Some(m) => deps.push(m.id),
                None => return Err(format!("“{}” has no matching {:?}", n.text, want)),
            }
        }
        for d in deps {
            if !need.contains(&d) {
                need.push(d);
            }
        }
        k += 1;
    }
    for id in &need {
        let n = g.node(*id).unwrap();
        if !program_op(n.op) {
            return Err(format!("{} cannot be used in a program (it works on whole datasets or reads samples that do not exist yet)", n.op.spec().title));
        }
    }
    let need: HashSet<u32> = need.into_iter().collect();
    // Regions: Loop and If blocks. Members = nodes that depend on the start (not via its end).
    let mut regions: Vec<Region> = vec![];
    for s in g.nodes.iter().filter(|n| need.contains(&n.id) && matches!(n.op, Op::LoopStart | Op::IfStart)) {
        let name = s.loop_decl().0;
        let want = if s.op == Op::LoopStart { Op::LoopEnd } else { Op::IfEnd };
        let e = g.nodes.iter().find(|m| m.op == want && m.loop_decl().0 == name).unwrap();
        if s.loop_decl().1 != e.loop_decl().1 {
            return Err(format!("“{name}”: start and end must declare the same values"));
        }
        let mut members: HashSet<u32> = HashSet::from([s.id]);
        let mut stack = vec![s.id];
        while let Some(id) = stack.pop() {
            for l in g.links.iter().filter(|l| l.from.0 == id) {
                if l.to.0 != e.id && need.contains(&l.to.0) && members.insert(l.to.0) {
                    stack.push(l.to.0);
                }
            }
            // Get / $$ readers of a variable inside follow it.
            if let Some(n) = g.node(id) {
                if n.op == Op::Var {
                    for m in g.nodes.iter().filter(|m| need.contains(&m.id) && dependencies(g, m).contains(&id)) {
                        if m.id != e.id && members.insert(m.id) {
                            stack.push(m.id);
                        }
                    }
                }
            }
        }
        members.insert(e.id);
        regions.push(Region { start: s.id, end: e.id, members, parent: None, depth: 0 });
    }
    // Nesting: the parent is the smallest other region containing this one's start.
    for i in 0..regions.len() {
        let mut best: Option<usize> = None;
        for j in 0..regions.len() {
            if i != j && regions[j].members.contains(&regions[i].start) && best.is_none_or(|b| regions[j].members.len() < regions[b].members.len()) {
                best = Some(j);
            }
        }
        regions[i].parent = best;
    }
    for i in 0..regions.len() {
        let mut d = 0;
        let mut p = regions[i].parent;
        while let Some(q) = p {
            d += 1;
            p = regions[q].parent;
            if d > 64 {
                return Err("Loop / If blocks are nested in a circle".into());
            }
        }
        regions[i].depth = d;
    }
    // Each node's innermost region.
    let mut region_of: HashMap<u32, Option<usize>> = HashMap::new();
    for id in &need {
        let r = (0..regions.len()).filter(|&i| regions[i].members.contains(id)).max_by_key(|&i| regions[i].depth);
        region_of.insert(*id, r);
    }
    // A region's end must not be used inside it, and nothing inside may be used outside.
    for l in &g.links {
        if !(need.contains(&l.from.0) && need.contains(&l.to.0)) {
            continue;
        }
        let (a, z) = (region_of[&l.from.0], region_of[&l.to.0]);
        let inside = |r: Option<usize>, of: Option<usize>| {
            let mut p = r;
            while let Some(q) = p {
                if Some(q) == of {
                    return true;
                }
                p = regions[q].parent;
            }
            of.is_none()
        };
        let from_end = regions.iter().position(|r| r.end == l.from.0);
        if let Some(e) = from_end {
            // An end's outputs are available in its parent region (and below).
            if !inside(z, regions[e].parent) || (z.is_some() && inside(z, Some(e))) && region_of[&l.to.0] == Some(e) {
                return Err("A loop / if end's outputs can only be used after the block".into());
            }
        } else if !inside(z, a) {
            let n = g.node(l.from.0).unwrap();
            let to = g.node(l.to.0).unwrap();
            return Err(format!("{} (node {}, “{}”) is inside a Loop / If block but used outside it by {} (node {}, “{}”): take values out through the block's end", n.op.spec().title, n.id, n.text.lines().next().unwrap_or(""), to.op.spec().title, to.id, to.text.lines().next().unwrap_or("")));
        }
    }
    let mut cx = Cx { g, code: vec![], regs: 0, out: HashMap::new(), arrays: HashMap::new(), regions, region_of, done: HashSet::new(), par: vec![] };
    gen_region(&mut cx, None, &need)?;
    Ok(Program { code: cx.code, regs: cx.regs as usize, arrays: cx.arrays.len(), par: cx.par })
}
/// The schedulable items of region `r`: its own nodes, and child regions as single items.
fn item_of(cx: &Cx, r: Option<usize>, id: u32) -> Option<u32> {
    let mut reg = cx.region_of.get(&id).copied().flatten();
    if reg == r {
        // The region's own start / end are handled by the block itself.
        if let Some(q) = r {
            if cx.regions[q].start == id || cx.regions[q].end == id {
                return None;
            }
        }
        return Some(id);
    }
    // Climb to the child of r that contains it.
    while let Some(q) = reg {
        if cx.regions[q].parent == r {
            return Some(cx.regions[q].start);
        }
        reg = cx.regions[q].parent;
    }
    None
}
fn gen_region(cx: &mut Cx, r: Option<usize>, need: &HashSet<u32>) -> Result<(), String> {
    // Items in r and their dependencies within r; Kahn order, ties by node id.
    let mut items: Vec<u32> = need.iter().filter_map(|id| item_of(cx, r, *id)).collect::<HashSet<_>>().into_iter().collect();
    items.sort();
    let mut deps: HashMap<u32, HashSet<u32>> = items.iter().map(|i| (*i, HashSet::new())).collect();
    for id in need {
        let Some(to) = item_of(cx, r, *id) else { continue };
        let n = cx.g.node(*id).unwrap();
        for d in dependencies(cx.g, n) {
            if let Some(from) = item_of(cx, r, d) {
                if from != to {
                    deps.get_mut(&to).unwrap().insert(from);
                }
            }
        }
    }
    let mut order = vec![];
    let mut placed: HashSet<u32> = HashSet::new();
    while order.len() < items.len() {
        let next = items.iter().find(|i| !placed.contains(i) && deps[i].iter().all(|d| placed.contains(d)));
        let Some(&i) = next else { return Err("The program has a cycle (a value depends on itself): use a Loop block".into()) };
        placed.insert(i);
        order.push(i);
    }
    for i in order {
        match cx.regions.iter().position(|q| q.start == i) {
            Some(q) if Some(q) != r => gen_block(cx, q, need)?,
            _ => gen_node(cx, i)?,
        }
    }
    Ok(())
}
/// Conservative dependence proof for a bulk array map. No source names or arithmetic
/// kernels are recognized: only disjoint index wiring and invariant zero ordering tokens.
fn prove_array_map(cx: &mut Cx, q: usize, s: &Node, e: &Node, no_exit: bool, body: std::ops::Range<usize>) -> Option<(Vec<u32>, Vec<(u32, usize)>)> {
    let g = cx.g;
    let input = |id, port| g.links.iter().find(|l| l.to == (id, port)).map(|l| l.from);
    let zero = |pin: Option<(u32, usize)>| pin.is_some_and(|(id, port)| {
        (port == 0 && g.node(id).is_some_and(|n| matches!(n.op, Op::ArrayNew | Op::ArraySet) || (n.op == Op::Constant && n.param(0).to_bits() == 0)))
        || cx.out.get(&(id, port)).is_some_and(|r| {
            cx.code.iter().any(|i| matches!(i, I::LoadF(d, x) if d == r && x.to_bits() == 0)) && cx.code.iter().all(|i| match i {
                I::LoadF(d, x) if d == r => x.to_bits() == 0,
                I::LoadU(d, _) | I::Mov(d, _) | I::F1(d, _, _) | I::F2(d, _, _, _) | I::Clamp(d, _, _, _) | I::Sel(d, _, _, _) | I::U2(d, _, _, _) | I::UToF(d, _) | I::FToU(d, _) | I::Time(d) | I::ArrGet(d, _, _) | I::ArrLen(d, _) => d != r,
                _ => true,
            })
        })
    });
    let vars = s.loop_decl().1;
    if !no_exit || cx.regions[q].parent.is_some() || !(vars.is_empty() || (vars.len() == 1 && zero(input(s.id, 1)) && zero(input(e.id, 1)))) { return None; }
    let name = |n: &Node| n.text.trim().to_ascii_lowercase();
    let mut private_names = HashMap::new();
    let mut owners = HashMap::new();
    for id in &cx.regions[q].members {
        let n = g.node(*id)?;
        if n.op == Op::ArrayNew {
            // Fixed-size allocation, unique to this iteration. Conditional allocation
            // is safe only when every access is inside that same conditional scope.
            let owner = cx.region_of[&n.id]?;
            let mut parent = owner;
            while parent != q {
                if g.node(cx.regions[parent].start)?.op != Op::IfStart { return None; }
                parent = cx.regions[parent].parent?;
            }
            owners.insert(name(n), owner);
            let (size, 0) = input(n.id, 0)? else { return None };
            let size = g.node(size).filter(|n| n.op == Op::Constant)?.param(0);
            if !size.is_finite() || size < 0. || size > MAX_CELLS as f64 || private_names.insert(name(n), size as usize).is_some() { return None; }
        }
    }
    if private_names.values().sum::<usize>() > MAX_CELLS { return None; }
    for n in &g.nodes {
        if matches!(n.op, Op::ArrayNew | Op::ArrayGet | Op::ArraySet | Op::ArrayLen) && private_names.contains_key(&name(n)) && !cx.regions[q].members.contains(&n.id) { return None; }
        if matches!(n.op, Op::ArrayGet | Op::ArraySet | Op::ArrayLen) && let Some(&owner) = owners.get(&name(n)) {
            if !cx.regions[owner].members.contains(&n.id) { return None; }
        }
    }
    let mut names = vec![];
    let mut stores = 0;
    let mut emits = false;
    for id in &cx.regions[q].members {
        let n = g.node(*id)?;
        match n.op {
            Op::EmitFace | Op::Time => return None,
            Op::ArrayGet | Op::ArrayLen if !private_names.contains_key(&name(n)) => return None,
            Op::Emit => emits = true,
            Op::ArraySet if !private_names.contains_key(&name(n)) => {
                if input(n.id, 0) != Some((s.id, 0)) { return None; }
                stores += 1;
                if !names.contains(&name(n)) { names.push(name(n)); }
            }
            _ => {}
        }
    }
    // VM's private write log uses the existing bounded sample storage. Require a fixed
    // count and a conservative upper bound including writes in nested loops: none allowed.
    if (stores == 0 && private_names.is_empty()) || (stores > 0 && emits) || cx.regions[q].members.iter().any(|id| g.node(*id).is_some_and(|n| n.op == Op::LoopStart && n.id != s.id && {
        // Nested arithmetic loops are fine only if they contain no writes.
        cx.regions.iter().any(|r| r.start == n.id && r.members.iter().any(|id| g.node(*id).is_some_and(|n| n.op == Op::ArraySet && !private_names.contains_key(&name(n)))))
    })) { return None; }
    let (id, 0) = input(s.id, 0)? else { return None };
    let n = g.node(id).filter(|n| n.op == Op::Constant)?;
    let count = n.param(0);
    if !count.is_finite() || count < 0. || count.ceil() > (MAX_ROWS / stores.max(1)) as f64 { return None; }
    let writes = names.into_iter().map(|name| cx.array(&name)).collect();
    let mut private: Vec<_> = private_names.into_iter().map(|(name, size)| (cx.array(&name), size)).collect();
    private.sort_unstable();
    for &(a, _) in &private {
        if !cx.code[body.clone()].iter().find_map(|i| match *i {
            I::ArrNew(id, _) if id == a => Some(true),
            I::ArrGet(_, id, _) | I::ArrSet(id, _, _) | I::ArrLen(_, id) if id == a => Some(false),
            _ => None,
        }).unwrap_or(false) { return None; }
    }
    Some((writes, private))
}
fn gen_block(cx: &mut Cx, q: usize, need: &HashSet<u32>) -> Result<(), String> {
    let (sid, eid) = (cx.regions[q].start, cx.regions[q].end);
    let s = cx.g.node(sid).unwrap().clone();
    let e = cx.g.node(eid).unwrap().clone();
    let vars = s.loop_decl().1;
    if s.op == Op::LoopStart {
        let count = cx.input_or(&s, 0);
        let k = cx.reg();
        cx.code.push(I::LoadF(k, 0.));
        let carried: Vec<R> = (0..vars.len())
            .map(|v| {
                let init = cx.input_or(&s, 1 + v);
                let c = cx.reg();
                cx.code.push(I::Mov(c, init));
                c
            })
            .collect();
        cx.out.insert((sid, 0), k);
        for (v, c) in carried.iter().enumerate() {
            cx.out.insert((sid, 1 + v), *c);
        }
        let top = cx.code.len();
        let test = cx.reg();
        cx.code.push(I::F2(test, F2::Lt, k, count));
        let exit_a = cx.code.len();
        cx.code.push(I::JmpIf0(test, 0));
        gen_region(cx, Some(q), need)?;
        let mut exit_b = None;
        if let Some(c) = cx.input(&e, 0) {
            exit_b = Some(cx.code.len());
            cx.code.push(I::JmpIf0(c, 0));
        }
        let next: Vec<R> = (0..vars.len())
            .map(|v| match cx.input(&e, 1 + v) {
                Some(n) => {
                    let t = cx.reg();
                    cx.code.push(I::Mov(t, n));
                    t
                }
                None => carried[v],
            })
            .collect();
        for (v, t) in next.iter().enumerate() {
            if *t != carried[v] {
                cx.code.push(I::Mov(carried[v], *t));
            }
        }
        let body_end = cx.code.len();
        let one = cx.konst(1.);
        cx.code.push(I::F2(k, F2::Add, k, one));
        cx.code.push(I::Jmp(top));
        let end = cx.code.len();
        // A proven integer stream is the only supported cross-iteration dependency.
        // Other carried values and early exits remain serial; memory needs its own proof.
        let eligible = exit_b.is_none()
            && cx.regions[q].parent.is_none()
            && cx.regions[q].members.iter().all(|id| cx.g.node(*id).is_some_and(|n| !matches!(n.op, Op::ArrayNew | Op::ArrayGet | Op::ArraySet | Op::ArrayLen | Op::EmitFace)));
        let stream = if eligible && vars.len() == 1 && cx.regions[q].members.iter().all(|id| cx.g.node(*id).is_some_and(|n| n.op != Op::Time)) {
            crate::stream::prove(cx.g, &s, &e).map(|step| StreamCarry { reg: carried[0], step })
        } else { None };
        let memory = prove_array_map(cx, q, &s, &e, exit_b.is_none(), exit_a + 1..body_end);
        if (eligible && (vars.is_empty() || stream.is_some())) || memory.is_some() {
            let (writes, private) = memory.unwrap_or_default();
            cx.par.push(ParLoop { top, body: exit_a + 1, body_end, exit: end, k, count, stream, writes, private });
        }
        cx.code[exit_a] = I::JmpIf0(test, end);
        if let Some(x) = exit_b {
            let c = match &cx.code[x] {
                I::JmpIf0(c, _) => *c,
                _ => unreachable!(),
            };
            cx.code[x] = I::JmpIf0(c, end);
        }
        for (v, c) in carried.iter().enumerate() {
            let o = cx.reg();
            cx.code.push(I::Mov(o, *c));
            cx.out.insert((eid, v), o);
        }
        let ko = cx.reg();
        cx.code.push(I::Mov(ko, k));
        cx.out.insert((eid, vars.len()), ko);
    } else {
        // If: the end's outputs start as the incoming values and take the block's values
        // only when the condition holds.
        let cond = cx.input_or(&s, 0);
        let outs: Vec<R> = (0..vars.len())
            .map(|v| {
                let init = cx.input_or(&s, 1 + v);
                cx.out.insert((sid, v), init);
                let o = cx.reg();
                cx.code.push(I::Mov(o, init));
                o
            })
            .collect();
        let skip = cx.code.len();
        cx.code.push(I::JmpIf0(cond, 0));
        gen_region(cx, Some(q), need)?;
        for (v, o) in outs.iter().enumerate() {
            if let Some(n) = cx.input(&e, v) {
                cx.code.push(I::Mov(*o, n));
            }
        }
        let end = cx.code.len();
        cx.code[skip] = I::JmpIf0(cond, end);
        for (v, o) in outs.iter().enumerate() {
            cx.out.insert((eid, v), *o);
        }
    }
    cx.done.insert(sid);
    cx.done.insert(eid);
    Ok(())
}
fn gen_node(cx: &mut Cx, id: u32) -> Result<(), String> {
    if !cx.done.insert(id) {
        return Ok(());
    }
    let n = cx.g.node(id).unwrap().clone();
    use Op::*;
    let p = |k: usize| n.param(k);
    let set = |cx: &mut Cx, port: usize, r: R| {
        cx.out.insert((id, port), r);
    };
    macro_rules! f1 {
        ($op:expr) => {{
            let a = cx.input_or(&n, 0);
            let d = cx.reg();
            cx.code.push(I::F1(d, $op, a));
            set(cx, 0, d);
        }};
    }
    macro_rules! f2 {
        ($op:expr) => {{
            let (a, c) = (cx.input_or(&n, 0), cx.input_or(&n, 1));
            let d = cx.reg();
            cx.code.push(I::F2(d, $op, a, c));
            set(cx, 0, d);
        }};
    }
    match n.op {
        Constant => {
            let r = cx.konst(p(0));
            set(cx, 0, r);
        }
        Add => f2!(F2::Add),
        Sub => f2!(F2::Sub),
        Mul => f2!(F2::Mul),
        Div => f2!(F2::Div),
        Pow => f2!(F2::Pow),
        Min => f2!(F2::Min),
        Max => f2!(F2::Max),
        Mod => f2!(F2::Mod),
        Atan2 => f2!(F2::Atan2),
        Hypot => f2!(F2::Hypot),
        Neg => f1!(F1::Neg),
        Abs => f1!(F1::Abs),
        Sin => f1!(F1::Sin),
        Cos => f1!(F1::Cos),
        Tan => f1!(F1::Tan),
        Tanh => f1!(F1::Tanh),
        Exp => f1!(F1::Exp),
        Ln => f1!(F1::Ln),
        Sqrt => f1!(F1::Sqrt),
        Floor => f1!(F1::Floor),
        Fract => f1!(F1::Fract),
        Sign => f1!(F1::Sign),
        Reroute | Var => {
            let r = cx.input_or(&n, 0);
            let r = if n.op == Var && cx.input(&n, 0).is_none() { cx.konst(p(0)) } else { r };
            set(cx, 0, r);
        }
        Get => {
            let (src, port) = cx.g.var_source(&n.text).ok_or_else(|| format!("no variable named {}", n.text))?;
            let r = *cx.out.get(&(src, port)).ok_or("variable used before it is computed")?;
            set(cx, 0, r);
        }
        Time => {
            let d = cx.reg();
            cx.code.push(I::Time(d));
            set(cx, 0, d);
        }
        Mix => {
            let (a, c, t) = (cx.input_or(&n, 0), cx.input_or(&n, 1), cx.input_or(&n, 2));
            let one = cx.konst(1.);
            let (u, x, y, d) = (cx.reg(), cx.reg(), cx.reg(), cx.reg());
            cx.code.extend([I::F2(u, F2::Sub, one, t), I::F2(x, F2::Mul, a, u), I::F2(y, F2::Mul, c, t), I::F2(d, F2::Add, x, y)]);
            set(cx, 0, d);
        }
        Clamp => {
            let a = cx.input_or(&n, 0);
            let (lo, hi) = (cx.konst(p(0)), cx.konst(p(1)));
            let d = cx.reg();
            cx.code.push(I::Clamp(d, a, lo, hi));
            set(cx, 0, d);
        }
        CMul | CDiv => {
            let (a, bb, c, e) = (cx.input_or(&n, 0), cx.input_or(&n, 1), cx.input_or(&n, 2), cx.input_or(&n, 3));
            let t: Vec<R> = (0..8).map(|_| cx.reg()).collect();
            let (re, im) = (cx.reg(), cx.reg());
            if n.op == CMul {
                // (a + bi)(c + ei) = (ac − be) + (ae + bc)i
                cx.code.extend([I::F2(t[0], F2::Mul, a, c), I::F2(t[1], F2::Mul, bb, e), I::F2(re, F2::Sub, t[0], t[1]), I::F2(t[2], F2::Mul, a, e), I::F2(t[3], F2::Mul, bb, c), I::F2(im, F2::Add, t[2], t[3])]);
            } else {
                // As num-complex: (ac + be)/|z|², (bc − ae)/|z|².
                cx.code.extend([
                    I::F2(t[0], F2::Mul, c, c), I::F2(t[1], F2::Mul, e, e), I::F2(t[2], F2::Add, t[0], t[1]),
                    I::F2(t[3], F2::Mul, a, c), I::F2(t[4], F2::Mul, bb, e), I::F2(t[5], F2::Add, t[3], t[4]),
                    I::F2(t[6], F2::Mul, bb, c), I::F2(t[7], F2::Mul, a, e), I::F2(im, F2::Sub, t[6], t[7]),
                    I::F2(re, F2::Div, t[5], t[2]), I::F2(im, F2::Div, im, t[2]),
                ]);
            }
            set(cx, 0, re);
            set(cx, 1, im);
        }
        ToPolar => {
            let (x, y) = (cx.input_or(&n, 0), cx.input_or(&n, 1));
            let (r, t) = (cx.reg(), cx.reg());
            cx.code.extend([I::F2(r, F2::Hypot, x, y), I::F2(t, F2::Atan2, y, x)]);
            set(cx, 0, r);
            set(cx, 1, t);
        }
        FromPolar => {
            let (r, t) = (cx.input_or(&n, 0), cx.input_or(&n, 1));
            let (c, s, x, y) = (cx.reg(), cx.reg(), cx.reg(), cx.reg());
            cx.code.extend([I::F1(c, F1::Cos, t), I::F1(s, F1::Sin, t), I::F2(x, F2::Mul, r, c), I::F2(y, F2::Mul, r, s)]);
            set(cx, 0, x);
            set(cx, 1, y);
        }
        Compare => {
            let op = [F2::Gt, F2::Lt, F2::Ge, F2::Le, F2::Eq][p(0).round().clamp(0., 4.) as usize];
            f2!(op)
        }
        Select => {
            let (c, a, e) = (cx.input_or(&n, 0), cx.input_or(&n, 1), cx.input_or(&n, 2));
            let d = cx.reg();
            cx.code.push(I::Sel(d, c, a, e));
            set(cx, 0, d);
        }
        Logic => {
            // 0 and, 1 or, 2 not, 3 xor (on > 0.5 truth).
            let (a, c) = (cx.input_or(&n, 0), cx.input_or(&n, 1));
            let half = cx.konst(0.5);
            let (ta, tc, d) = (cx.reg(), cx.reg(), cx.reg());
            cx.code.extend([I::F2(ta, F2::Gt, a, half), I::F2(tc, F2::Gt, c, half)]);
            match p(0).round() as i64 {
                0 => cx.code.push(I::F2(d, F2::Min, ta, tc)),
                1 => cx.code.push(I::F2(d, F2::Max, ta, tc)),
                2 => {
                    let one = cx.konst(1.);
                    cx.code.push(I::F2(d, F2::Sub, one, ta));
                }
                _ => {
                    let x = cx.reg();
                    cx.code.extend([I::F2(x, F2::Sub, ta, tc), I::F1(d, F1::Abs, x)]);
                }
            }
            set(cx, 0, d);
        }
        IntConst => {
            let v = n.text.trim().parse::<u64>().map_err(|_| format!("Integer “{}” is not a whole number 0…2⁶⁴−1", n.text))?;
            let d = cx.reg();
            cx.code.push(I::LoadU(d, v));
            set(cx, 0, d);
        }
        IntOp => {
            let op = [U2::Add, U2::Sub, U2::Mul, U2::Xor, U2::Shl, U2::Shr, U2::And, U2::Or, U2::Mod, U2::Eq, U2::Lt][p(0).round().clamp(0., 10.) as usize];
            let a = cx.input_or(&n, 0);
            let c = match cx.input(&n, 1) {
                Some(r) => r,
                None => {
                    let d = cx.reg();
                    cx.code.push(I::LoadU(d, n.defaults.get(1).copied().unwrap_or(0.) as u64));
                    d
                }
            };
            let d = cx.reg();
            cx.code.push(I::U2(d, op, a, c));
            set(cx, 0, d);
        }
        IntToFloat => {
            let a = cx.input_or(&n, 0);
            let d = cx.reg();
            cx.code.push(I::UToF(d, a));
            set(cx, 0, d);
        }
        FloatToInt => {
            let a = cx.input_or(&n, 0);
            let d = cx.reg();
            cx.code.push(I::FToU(d, a));
            set(cx, 0, d);
        }
        ArrayNew => {
            let size = cx.input_or(&n, 0);
            let a = cx.array(&n.text);
            cx.code.push(I::ArrNew(a, size));
            let z = cx.konst(0.);
            set(cx, 0, z);
        }
        ArrayGet => {
            let i = cx.input_or(&n, 0);
            let a = cx.array(&n.text);
            let d = cx.reg();
            cx.code.push(I::ArrGet(d, a, i));
            set(cx, 0, d);
        }
        ArraySet => {
            let (i, v) = (cx.input_or(&n, 0), cx.input_or(&n, 1));
            let a = cx.array(&n.text);
            cx.code.push(I::ArrSet(a, i, v));
            let z = cx.konst(0.);
            set(cx, 0, z);
        }
        ArrayLen => {
            let a = cx.array(&n.text);
            let d = cx.reg();
            cx.code.push(I::ArrLen(d, a));
            set(cx, 0, d);
        }
        Emit => {
            let regs: [R; 11] = std::array::from_fn(|k| cx.input_or(&n, k));
            cx.code.push(I::Emit(regs));
            let z = cx.konst(0.);
            set(cx, 0, z);
        }
        EmitFace => {
            let regs: [R; 3] = std::array::from_fn(|k| cx.input_or(&n, k));
            cx.code.push(I::Face(regs));
            let z = cx.konst(0.);
            set(cx, 0, z);
        }
        Expression => gen_expression(cx, &n)?,
        LoopStart | LoopEnd | IfStart | IfEnd => return Err("internal: block node scheduled as a plain node".into()),
        other => return Err(format!("{} cannot be used in a program", other.spec().title)),
    }
    Ok(())
}
/// An Expression compiles to the same basic instructions (it is shorthand for maths nodes).
fn gen_expression(cx: &mut Cx, n: &Node) -> Result<(), String> {
    use expr::E;
    let prog = expr::parse_program(&n.text).map_err(|e| format!("Expression “{}”: {e}", n.text))?;
    let pins = expr::dollar_vars(&n.text);
    let globals = expr::global_vars(&n.text);
    let mut inputs: Vec<R> = (0..4 + pins.len()).map(|p| cx.input_or(n, p)).collect();
    for g in &globals {
        let src = cx.g.var_source(g).ok_or_else(|| format!("no variable named {g}"))?;
        inputs.push(*cx.out.get(&src).ok_or("variable used before it is computed")?);
    }
    let scratch: Vec<R> = (0..prog.slots).map(|_| cx.reg()).collect();
    fn emit(cx: &mut Cx, e: &E, inputs: &[R], npins: usize, scratch: &[R]) -> Result<R, String> {
        Ok(match e {
            E::Num(x) => cx.konst(*x),
            E::Var(k) => match *k {
                0..=3 => inputs[*k],
                k if k >= 300 => scratch[k - 300],
                k if k >= 200 => inputs[4 + npins + (k - 200)],
                k if k >= 100 => inputs[4 + (k - 100)],
                15 => {
                    let d = cx.reg();
                    cx.code.push(I::Time(d));
                    d
                }
                _ => return Err("sample fields (re, im, n, …) and the index i are not available in a program; use loop values".into()),
            },
            E::Neg(a) => {
                let a = emit(cx, a, inputs, npins, scratch)?;
                let d = cx.reg();
                cx.code.push(I::F1(d, F1::Neg, a));
                d
            }
            E::Bin(op, a, bb) => {
                let (a, bb) = (emit(cx, a, inputs, npins, scratch)?, emit(cx, bb, inputs, npins, scratch)?);
                let d = cx.reg();
                let op = match op {
                    '+' => F2::Add,
                    '-' => F2::Sub,
                    '*' => F2::Mul,
                    '/' => F2::Div,
                    '%' => F2::Mod,
                    _ => F2::Pow,
                };
                cx.code.push(I::F2(d, op, a, bb));
                d
            }
            E::Call(name, args) => {
                let a: Vec<R> = args.iter().map(|x| emit(cx, x, inputs, npins, scratch)).collect::<Result<_, _>>()?;
                let d = cx.reg();
                let one = |op| I::F1(d, op, a[0]);
                let two = |op| I::F2(d, op, a[0], a[1]);
                let ins = match *name {
                    "sin" => one(F1::Sin),
                    "cos" => one(F1::Cos),
                    "tan" => one(F1::Tan),
                    "asin" => one(F1::Asin),
                    "acos" => one(F1::Acos),
                    "atan" => one(F1::Atan),
                    "sinh" => one(F1::Sinh),
                    "cosh" => one(F1::Cosh),
                    "tanh" => one(F1::Tanh),
                    "exp" => one(F1::Exp),
                    "ln" => one(F1::Ln),
                    "log10" => one(F1::Log10),
                    "sqrt" => one(F1::Sqrt),
                    "abs" => one(F1::Abs),
                    "floor" => one(F1::Floor),
                    "ceil" => one(F1::Ceil),
                    "fract" => one(F1::Fract),
                    "sign" => one(F1::Sign),
                    "finite" => one(F1::Finite),
                    "isnan" => one(F1::IsNan),
                    "isinf" => one(F1::IsInf),
                    "atan2" => two(F2::Atan2),
                    "min" => two(F2::Min),
                    "max" => two(F2::Max),
                    "pow" => two(F2::Pow),
                    "hypot" => two(F2::Hypot),
                    "mod" => two(F2::Mod),
                    "powi" => two(F2::Powi),
                    "gt" => two(F2::Gt),
                    "lt" => two(F2::Lt),
                    "ge" => two(F2::Ge),
                    "le" => two(F2::Le),
                    "eq" => two(F2::Eq),
                    "totallt" => two(F2::TotalLt),
                    "select" => I::Sel(d, a[0], a[1], a[2]),
                    "clamp" => {
                        let (lo, hi) = (cx.reg(), cx.reg());
                        cx.code.extend([I::F2(lo, F2::Min, a[1], a[2]), I::F2(hi, F2::Max, a[1], a[2])]);
                        I::Clamp(d, a[0], lo, hi)
                    }
                    _ => {
                        // mix(a, b, t) = a·(1 − t) + b·t
                        let (one_r, u, x, y) = (cx.konst(1.), cx.reg(), cx.reg(), cx.reg());
                        cx.code.extend([I::F2(u, F2::Sub, one_r, a[2]), I::F2(x, F2::Mul, a[0], u), I::F2(y, F2::Mul, a[1], a[2])]);
                        I::F2(d, F2::Add, x, y)
                    }
                };
                cx.code.push(ins);
                d
            }
        })
    }
    for (slot, e) in &prog.stmts {
        let v = emit(cx, e, &inputs, pins.len(), &scratch)?;
        cx.code.push(I::Mov(scratch[*slot], v));
    }
    let v = emit(cx, &prog.result, &inputs, pins.len(), &scratch)?;
    let id = n.id;
    cx.out.insert((id, 0), v);
    let nlocals = expr::assigned(&n.text).0.len();
    for k in 0..nlocals {
        cx.out.insert((id, 1 + k), scratch[k]);
    }
    Ok(())
}
