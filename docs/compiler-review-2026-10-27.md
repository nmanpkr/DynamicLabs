# Compiler and generator review, 2026-10-27

Reviewed the node roadmap, the research-workspace changelog, and the implementations in `program.rs`, `programs.rs`, `jit.rs`, `nodes.rs` and the native generators.

## Implemented in this pass

- **Mapping no longer replays disconnected generator nodes.** `Graph::evaluate` previously evaluated every disconnected node for editor previews, including the generator's Loop End nodes. The generated samples already exist at this point; executing those loops as dataset columns duplicates work. A regression test failed on that behavior before the fix and now checks that default mapping returns the same points without generator preview columns. Disconnected mapping-node previews still work.
- **Inline Emit writes initialized samples.** Generated code checks capacity, writes the ten field bit patterns and a valid static status reference, then advances the row count. Only growth calls Rust. A full row buffer is transferred directly into the output when possible. The first prototype used eleven raw words and converted afterward; it passed exactness tests but added copying, so it was replaced.
- **Status lowering preserves existing rounding rules.** Positive fractions are tested after truncation rather than adding 0.5, which can round values immediately below a half-integer incorrectly. NaNs, negative values, infinities and out-of-range codes preserve VM behavior. Tests cover every status boundary and the adjacent representable floats.
- **FIR is cached as well as machine code.** Previously `Graph::generate_dataset` rebuilt FIR even on a JIT cache hit. Up to eight compiled programs are retained. Comparisons include ordered nodes and links, expression/declaration text, parameter bits and default-input bits. Canvas positions, sizes and comments do not affect the compiled program. Signed zero and NaN payloads are distinguished.
- **Quality exposes the JIT switch.** "Compile node programs to machine code" changes execution for future node generations across panels. It is a process-wide execution switch, not a saved per-panel setting.
- **Benchmarks cover the actual modes.** The old benchmark now prints microsecond-scale differences. `generation_mode_performance` measures generation plus XYZ mapping for Built-in, Simple, prepared Advanced VM, prepared Advanced JIT, and the normal Advanced generation path. Each result is checked against native sample counts, triangles and projected points. It also reports cold graph/FIR/JIT preparation separately. Neither benchmark measures drawing, dense pixel rendering, GPU rendering or exports.

## Corrections and remaining work

| Handoff item | Review finding / next requirement |
|---|---|
| Split random streams | Implemented in the subsequent stream pass for one proven affine/GF(2) carried state, including fixed-count nested draws. All five chaos sources now split exactly. Dynamic counts and the 4D/5D accepted-count sampler stay serial. See `stream-splitting-performance-2026-10-27.md`. |
| Private arrays | Not implemented. Array lifetime, full initialization, control flow and later reads all need proof. Allocating one array per worker without that proof can change results. |
| Triangle output in parallel | The existing helper joins sample rows only. It does not concatenate/rebase triangle lists. `EmitFace` remains excluded from parallel-loop eligibility. Face/row rebasing and ordered output need implementation before mesh loops can be parallelized safely. |
| Faster libm calls | Keep the existing Rust operations for exactness. Merely registering symbols does not establish a speedup or prove that a different platform entry point has the same behavior. Measure wrapper overhead before changing it. |
| Escape-loop optimization | Constant/copy propagation, register liveness and disassembly remain worthwhile. They must preserve loop-carried values, instruction ordering and runaway protection. No source-specific replacement was introduced. |
| Compilation time | Large programs still incur Cranelift compilation. FIR caching removes repeated graph compilation for unchanged programs; it does not remove the first machine-code compilation. |
| Tiny-job scheduling | Small jobs still begin in the VM while background JIT compilation runs on a miss. Deferring compilation until a second run remains an option to measure. |
| GPU compilation | Deferred as in the handoff. The current CPU exactness requirement does not establish a portable GPU f64 implementation. |

The native numerical definitions and libm implementations were retained. Existing native/VM/JIT comparisons remain the acceptance gate; their NaN/signed-zero allowances are unchanged. Speed measurements at default settings do not prove parity at every location or setting.

Final validation and measured performance are recorded in `node-generators-roadmap.md` after the final test and benchmark runs.
