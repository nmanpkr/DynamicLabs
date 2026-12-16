# Node generators: status and end goal

This note is for anyone working on the code (people or coding agents such as Codex or Claude).

## The rule: 1:1

A fractal built from nodes must give **exactly** the same result as the built-in source, at **every** location and setting. That means:

- the same samples,
- every value bit for bit,
- the same per-sample statuses,
- the same colouring and seam rules.

"Close" does not count. Any new node generator ships with a test that compares it against the native source at many locations (see `presets::tests::node_generators_match_native_sources_exactly_everywhere`).

## The end goal: compiled node programs

Today some building blocks are big native nodes:

- **Iterate** runs a whole escape-time loop.
- **Zeta** evaluates ζ(s).
- **Grid** and **Sequence** lay out the samples.

The goal is for the graph itself to express that logic with small, general blocks:

- **Loop blocks**: repeat N times, or while a condition holds, with loop-carried values (like Unreal's loop nodes and material functions).
- **If / branch blocks**, comparisons, and select.
- **Typed values**: real, complex, 2-D/3-D vectors, integers, booleans; then arrays and streams (for example a random stream with jump-ahead, for chaos-game constructions).
- **Row shaping**: domains (grid, sequence, volume), filters (keep), early stop (orbits), and expansion (several samples per input, as the logistic map's retained iterates need).

The graph is then **compiled** into one program, a "fractal shader", which can run in three places:

- **On the CPU**: the reference implementation, in f64 / double-double / perturbation as the zoom requires.
- **On the GPU**: WGSL, as the escape-time and IFS paths already do for fixed formulas.
- **As a saved package**: a compiled package that can be loaded and run anywhere the app runs, including render farms and the command line.

Deep zoom must keep working. The compiler has to recognise when a program can be perturbed, and fall back to double-double or report the depth limit when it can't, just as the custom-formula engine does today (`formula.rs`: `perturb_capable`, `dd_capable`).

## Requirements from the owner (2026-10-27)

- **16/16 sources must be built from nodes.** The bifurcation view is the one still missing.
- **The big all-in-one nodes are shortcuts, not the target design.** Iterate, Zeta, Surface, Random stream and Complex power should be rebuilt from primitive blocks (loop, if/branch, typed values, lists, maths), with the same 1:1 tests guarding every step. Treat today's versions as temporary.

## Status (2026-10-27, part 3): 16/16 as basic-node programs

**Generate with** (Source section): **Built-in** (native code, the default) | **Nodes: simple** (the built-in source as one Source node, nodes after it) | **Nodes: advanced** (the whole fractal as a node program). The docs and tooltips say which is which.

**Advanced = node programs of basic nodes only:**
- Loop Start/End and If Start/End blocks.
- Maths and Expressions (shorthand for maths nodes; they compile to the same instructions).
- Compare, Select and Logic.
- 64-bit integers: the random generators are LCG / xorshift built from multiply, add, xor and shift.
- Arrays.
- Emit sample and Emit triangle.

`program.rs` compiles them to **FIR**: register bytecode with jumps, arrays, emits and parallel-loop markers. A VM runs it.

The old single-purpose nodes (Iterate, Zeta, Surface, Random stream, Complex power, Grid, Sequence, Volume, Samples) are no longer offered in the add menu or used by any generator. They only load in old graphs.

**1:1:** all 16 sources match the native generators bit for bit: values, statuses, row lists, triangles, display mode.
- `node_generators_match_native_sources_exactly_everywhere`: Mandelbrot and Julia over 17 windows each, down to 1e-13 wide, at caps 60/400/2000, plus orbit, Lissajous, zeta and logistic.
- `loop_and_random_generators_match_native_sources_exactly`: chaos games, Mandelbulb orbit and volume, additive zeta, 4-D/5-D.
- `bifurcation_program_matches_native_exactly`: up to 4 566 samples, 926 triangles and the real slice.
- `generation_modes_round_trip`.

How the harder ones are written:
- **ζ** is written out from complex exp, ln and division exactly as num-complex does them, corner cases included.
- **The Mandelbulb mesh** is marching tetrahedra with an edge table in an array.
- **The bifurcation view**:
  - period detection with nested loops;
  - a stable insertion sort by angle (total order), which matches Rust's stable sort;
  - sheets and faces kept in arrays.

**Speed: machine code (Cranelift JIT, `src/jit.rs`).** FIR is compiled to native code.
- **Inline:** plain IEEE operations (+ − × ÷ √, comparisons, integer ops, conversions, array cells). `rem_euclid` on whole numbers in [1, 2^53) uses the exact integer remainder.
- **Called as the same Rust functions the VM uses:** powf, hypot, atan2, min/max, floor and the transcendental functions. So results are bit for bit identical: `jit::tests::every_operation_matches_the_vm_bit_for_bit` covers every op on NaN, ±0, ±∞, subnormals, huge values and 2^53, and every source test compares JIT with VM.
- **Background compile:** the VM runs while the machine code compiles on another thread. Small jobs finish in the VM; bigger ones switch over as soon as the code is ready.
- **Cache:** compiled code is kept for the last 8 programs, so re-renders and animation frames start straight in machine code.
- **Fallback:** if compiling fails, the VM runs. `jit::ENABLED` switches it off.

Measured at default settings (`presets::tests::node_program_speed`, 24-core machine, a busy desktop, so ±30%). Each column is node time ÷ built-in time:

| Source | VM | JIT, cached |
|---|---|---|
| Zeta domain | 1.2× | **0.2×** (5× faster than built-in) |
| Zeta path | 2× | **0.7×** |
| Mandelbrot | 3× | **0.7–0.9×** |
| Julia | 2× | **0.9–1.1×** |
| Bifurcation | 20× | 1.2–1.6× |
| Lissajous | 3× | 1.3× |
| Logistic | 1.7× | 1.5× |
| Mandelbulb volume | 30× | 1.8× |
| Sierpinski family, Koch | 12–19× | 2.1–3.3× |
| Additive zeta, orbits (< 1 ms jobs) | 1–20× | 2.5–9× (well under a millisecond) |

**First runs** of a new program cost the compile on top:
- most programs: 1–3 ms;
- Mandelbulb volume, 10 900 instructions: about 120 ms;
- ζ, 1 800 instructions with ζ unrolled: about 70 ms.

**Still behind the built-in sources:**
1. **Serial loops dominated by callbacks.** The chaos games call Emit, hypot and atan2 each point. Possible fixes: inline Emit into a pre-reserved buffer; random-stream jump-ahead (LCG/xorshift are linear) to run the points loop on all cores.
2. **Loops with scratch arrays** (bifurcation tails, Mandelbulb voxels) are serial. Private per-iteration arrays would let them run in parallel.
3. **Compile time** of very large programs. Cranelift's `opt_level=none` for first runs, or splitting functions.
4. **GPU:** FIR → WGSL for the pixel renderer and parallel generators.

## Overhead improvements (2026-10-27, evening)

Two general changes are implemented:
- JIT cache lookups use an exact binary structural key instead of formatting FIR as text. Float bits, instruction kinds, registers, arrays and parallel-loop metadata are included. Keys are rebuilt from the current program, so public program edits cannot reuse stale code; there is no hash-collision risk.
- Parallel JIT execution creates one context per chunk and reuses it across iterations, instead of allocating a context for every sample. Register state, sample order, row limits and error handling are unchanged.

Three before/after runs of `node_program_speed`, release/offline, single test thread. Median cached generation times in milliseconds:

| Source | Before | After | After / native (median ratio) |
|---|---:|---:|---:|
| Bifurcation | 21.6 | 19.9 | 1.6 |
| Sierpinski triangle | 6.4 | 6.0 | 3.0 |
| Sierpinski carpet | 5.8 | 4.5 | 2.7 |
| Vicsek | 4.8 | 4.4 | 2.5 |
| Cantor dust | 4.9 | 4.4 | 2.2 |
| Koch snowflake | 5.6 | 4.9 | 2.6 |
| Mandelbulb volume | 147.9 | 154.0 | 2.0 |
| Mandelbulb orbit | 0.1 | 0.1 | 2.9 |
| Mandelbrot | 3.6 | 3.5 | 1.0 |
| Julia | 3.0 | 3.1 | 1.1 |
| Quadratic orbit | <0.05 | <0.05 | 1.1 |
| Zeta domain | 19.5 | 23.3 | 0.2 |
| Zeta path | 0.6 | 0.4 | 0.7 |
| Additive zeta | 0.1 | 0.1 | 2.8 |
| Lissajous | 0.3 | 0.3 | 1.5 |
| Logistic | 3.7 | 3.7 | 1.4 |

These short runs on a busy desktop remain noisy: some sources measured slower. They do not establish a broad generator speedup or meet the native-speed goal. Sub-millisecond jobs are limited by the benchmark's 0.1 ms print precision. Ratios are medians of per-run ratios, not ratios of the median times.

A separate optimized Rust microbenchmark, using the actual extracted key function and synthetic FIR, compared 1,000 key constructions per run (three runs). At 10,908 instructions, median key construction fell from 642.379 microseconds to 28.714 microseconds, about 22x faster. This measures key construction only, not generation or the complete cache lookup.

Validation: `desktop/test.bat` passed 193 tests, 0 failed, 31 ignored; this includes all native/VM/JIT generator comparisons, JIT operation edge cases and the new float-bit/cache-key regression check. The ignored speed benchmark passed separately on all three final runs. `desktop/build.bat` succeeded (19 dead-code warnings). No dependencies added.

Local raw evidence is in `.scratch/node-tests-chunk-reuse.txt`, `.scratch/node-speed-before-{2,3}.txt`, `.scratch/node-speed-final-{1,2,3}.txt`, `.scratch/node-speed-measurements.json`, `.scratch/cache-key-bench.{rs,txt}` and `.scratch/node-build-after.txt`, relative to the parent research workspace. The first baseline run was captured in the chat tool output and transcribed into the measurements JSON.

## Compiler review and current mode timings (2026-10-27, later evening)

The follow-up review implemented direct initialized-sample Emit writes, an exact eight-entry FIR cache, exclusion of generator nodes from disconnected mapping previews, and the Quality JIT switch. The raw-word Emit prototype was replaced because deferred conversion added copying. Small parallel chunks now start with 16 sample slots rather than 128.

Median milliseconds from three separate release/offline runs at default settings. Built-in and Simple include native generation plus XYZ mapping. VM uses a prepared Advanced program. Advanced uses the normal app path with warm FIR/JIT caches, including XYZ mapping. Drawing, dense pixel images, GPU rendering and exports are excluded.

| Source | Built-in | Simple | Advanced VM | Advanced JIT (app) |
|---|---:|---:|---:|---:|
| Bifurcation | 16.846 | 20.688 | 412.336 | 32.843 |
| Sierpinski triangle | 4.074 | 6.070 | 48.687 | 10.342 |
| Sierpinski carpet | 3.386 | 6.080 | 48.147 | 10.448 |
| Vicsek | 4.018 | 7.129 | 44.410 | 8.269 |
| Cantor dust | 3.576 | 5.883 | 35.404 | 6.672 |
| Koch snowflake | 2.934 | 5.578 | 63.064 | 11.046 |
| Mandelbulb volume | 103.040 | 111.475 | 3348.625 | 187.441 |
| Mandelbulb orbit | 0.018 | 0.028 | 0.150 | 0.048 |
| Mandelbrot | 4.513 | 7.579 | 18.305 | 6.912 |
| Julia | 3.905 | 5.766 | 11.651 | 6.265 |
| Quadratic orbit | 0.003 | 0.012 | 0.052 | 0.034 |
| Zeta domain | 119.127 | 121.969 | 149.811 | 29.507 |
| Zeta path | 0.810 | 0.736 | 1.546 | 0.770 |
| Additive zeta | 0.017 | 0.023 | 0.373 | 0.104 |
| Lissajous | 0.190 | 0.200 | 0.885 | 0.327 |
| Logistic | 3.906 | 7.739 | 9.442 | 8.231 |

These are short measurements on a busy desktop. Simple can occasionally measure faster than Built-in despite sharing its generator. They do not establish a broad generation speedup or native-speed parity. Generation-only before/after medians, prepared-JIT times, cold compilation costs and all individual runs are in [the performance report](node-performance-2026-10-27.md) and [JSON data](node-performance-2026-10-27.json).

Validation: 197 active tests passed, 0 failed, 32 ignored; all six final benchmark runs passed separately. The release executable rebuilt successfully with 19 dead-code warnings. The earlier failing generator-preview regression now passes. No dependencies added.

[The implementation review](compiler-review-2026-10-27.md) records the remaining work and corrects the handoff: LCG jump-ahead needs affine composition rather than modular division, and triangle concatenation/rebasing is not implemented by the current parallel helper. Native numerical operations were retained. Random streams, private arrays, cheaper libm calls, escape-loop analysis and first-compilation cost remain optimization targets.

## Random-stream splitting and shared mapping (2026-10-27)

The compiler now proves and splits one loop-carried integer stream from basic nodes: wrapping affine maps modulo 2^64 and GF(2) affine XOR/shift maps. Fixed-count nested draws are composed into the per-input step. Shared jump powers initialize each chunk at its exact serial seed; rows join in order, and the final seed includes filtered-out iterations. No source name or fixed multiplier is special-cased.

All five chaos sources qualify. Unknown/nonlinear or dynamic recurrences, extra carried state, early exit, arrays and triangle output stay serial. The 4D/5D sampler still carries an accepted-row count and remains serial.

Shared overhead fixes accompany splitting: JIT bodies write back only persistent stream state; sample buffers use lazy bounded chunk-size hints; merging reserves once. Direct field-to-XYZ projection avoids column copies for both Simple and Advanced. Editor previews and nontrivial mappings retain their existing evaluator.

Median milliseconds, three release/offline runs before and after, including CPU generation and XYZ mapping. Built-in and Simple columns show after; VM/JIT show before -> after. Drawing, dense pixel images, GPU rendering and exports are excluded.

| Source | Built-in | Simple | Advanced VM | Advanced JIT app |
|---|---:|---:|---:|---:|
| Sierpinski triangle | 3.579 | 2.897 | 49.996 -> 7.239 | 10.149 -> 1.675 |
| Sierpinski carpet | 2.276 | 2.411 | 44.233 -> 6.367 | 6.846 -> 1.490 |
| Vicsek | 2.520 | 2.988 | 34.518 -> 4.146 | 6.862 -> 1.041 |
| Cantor dust | 2.190 | 2.046 | 36.312 -> 4.848 | 7.285 -> 1.090 |
| Koch snowflake | 2.959 | 2.102 | 50.519 -> 5.221 | 8.931 -> 1.026 |

Advanced JIT improved 4.59-8.70x in this pass for these five sources and measured 1.53-2.88x faster than Built-in at these defaults. Advanced VM improved 6.91-9.68x. Built-in numerical algorithms are unchanged; incidental control timings remain noisy. This does not establish parity at every setting or across all sources: Mandelbulb volume and bifurcation remain roughly 2x and 1.7x slower in the app path.

The [full before/after report](stream-splitting-performance-2026-10-27.md) and [individual runs](stream-splitting-performance-2026-10-27.json) include all 16 sources, Built-in, Simple, VM/JIT, generation-only timings and cold preparation costs.

Validation: 202 active tests passed, 0 failed, 32 ignored. All six final benchmark runs passed; release rebuilt with 19 dead-code warnings. Native comparisons explicitly include serial VM, parallel VM and JIT and full 160x160 chaos cases. Independent tests cover 1/2/4 threads, zero/nondivisible counts, filters, final state, wrapping extremes, biased/masked GF(2) transforms, jumps beyond 2^40, rejected unsafe shapes and direct-projection float bits. No new dependencies.

## Where things are

- **Node types and evaluation:** `src/nodes.rs`
  - `Op`, `apply`, `Graph::generate_dataset`, `Graph::generator_part`
  - the expression language: `expr`
- **Per-source generator graphs:** `src/presets.rs` (`node_generator`, `open_as_nodes`, `node_buildable`)
- **Null source and the generator hook:** `src/math.rs` (`Source::Null`, `Settings::generator`, `escape_time`)
- **Pixel-image sync:** `src/main.rs` (`sync_generators`)
- **Editor:** `src/node_editor.rs`
