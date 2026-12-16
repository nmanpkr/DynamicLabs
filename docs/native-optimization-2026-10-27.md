# Native generator optimization, 2026-10-27

This pass applies ordered parallel work and compact mesh storage to the Rust Mandelbulb and bifurcation generators. Simple generation calls these same generators and inherits the improvements. Advanced graph builders, FIR compiler, VM and JIT source were unchanged.

## Mandelbulb

- The voxel inside/outside pass uses an indexed Rayon iterator. Each orbit retains its original arithmetic and stopping behavior, and collection preserves voxel order.
- Iteration reuses its already computed radius for the spherical step. The original step's radius sum has a leading positive zero; the squared terms are nonnegative, so the reused radius is identical on accepted finite iterations. The frozen serial oracle checks both iteration results and complete meshes.
- Surface edge deduplication uses a direct table indexed by the lower voxel id and one of seven tetrahedral offsets. Entries are 32-bit vertex-id-plus-one values; first-use vertex creation and triangle orientation retain their original traversal order.
- Inside/outside corner lists and the one/two triangles per tetrahedron use stack arrays, removing per-tetrahedron temporary allocations.
- Sample-field calculation runs in parallel over the ordered vertex list.

The dense edge table trades bounded memory for lookup speed: 28 bytes per voxel, about 7 MiB at the default 64-cubed volume and 37.5 MiB at the native 112-cubed cap. The shared Surface node also uses this implementation. Its existing four-million-cell domain budget bounds the table to approximately 107 MiB. Other mesh/output buffers are additional.

## Bifurcation

- Parameter-grid orbits and real-slice orbits run independently through indexed parallel iterators. A deterministic merge restores the original y/x order, then appends the real slice in x order after mesh construction.
- Orbit buffers are task-local and reused across their partitions. Keeping the last half of the tail uses an in-place move instead of allocating a second vector with `split_off`.
- Each low-period sheet stores a contiguous row start and length. This replaces a heap-allocated vector of individual indices at each grid point. Triangle construction obtains the same indices as start plus branch number and retains the original cell/branch order and jump tests.
- Row outputs reserve their combined capacity before merging. Sorting remains stable and uses the same angle comparison and values as before.

## Validation

`src/native_reference.rs` contains the frozen old serial implementations, compiled only for tests. It deliberately retains the original hash map, temporary vectors, numerical routines and traversal rather than delegating to the optimized routines.

New regression tests compare every sample field's bits, statuses, warnings, ordered vertices and triangle indices against those references. Coverage includes all 256 single-cube inside/outside cases, multiple shared-edge volumes, native Mandelbulb resolutions through 64 and powers through 16, tiny/zero/escaped orbits, bifurcation sample counts through 128, views with and without the real slice, empty outputs, and one/two/four threads. The existing native-versus-node checks still exercise Auto, VM and Native JIT.

Final full suite: **217 passed, 0 failed, 32 ignored** (`.scratch/native-accepted-tests.txt`). Three final all-mode benchmarks also passed after the full suite completed, without overlapping tests or builds.

## Measured results

Three-run default-workload medians, CPU generation plus XYZ mapping:

| Source | Built-in before / after ms | Simple before / after ms | Native speedup |
|---|---:|---:|---:|
| Mandelbulb | 93.992 / 14.195 | 90.307 / 15.743 | 6.62x |
| Bifurcation | 14.076 / 4.876 | 17.131 / 6.032 | 2.89x |

Built-in is now the fastest measured mode for both. Warm Advanced JIT measured 65.726 ms for Mandelbulb and 15.435 ms for bifurcation, respectively 4.63x and 3.17x the new native times. VM measured 2725.251 ms and 80.602 ms. These node paths were unchanged; their raw timing shifts are retained in the report. Unchanged controls also moved, including Mandelbrot VM from 9.393 to 11.136 ms and Zeta Built-in from 101.394 to 110.432 ms. Do not attribute those movements to deliberate backend changes without separate profiling.

Full sixteen-source/four-mode before-and-after medians, preparation costs, and individual measurements are in `native-performance-2026-10-27.md` and its companion JSON. Logs are `.scratch/native-before-modes-{1,2,3}.txt` and `.scratch/native-accepted-modes-{1,2,3}.txt` in the parent workspace. The prior Advanced optimization results in `mesh-performance-2026-10-27.md` remain historical; its native-parity target is superseded by the faster native implementation here.

