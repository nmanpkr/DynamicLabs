# Array-loop compiler and mesh-source performance review

This pass keeps the numerical generators in Built-in and Simple unchanged. It optimizes Advanced programs built from ordinary arithmetic, Loop/If, array, Emit and triangle nodes. No compiler branch recognizes a source name or calls a native fractal kernel.

## Compiler changes

- A top-level loop may run in parallel when its shared arrays are only written at the loop's exact index and are never read inside that loop. Iterations own disjoint cells, including conditional writes. Other index expressions and shared reads are rejected.
- Fixed-size scratch arrays allocated inside an iteration can be private to a worker. The proof requires one allocation per name, allocation before access, and no access outside the allocation's owning conditional scope or outer loop. Nested computation and private array reads/writes are allowed. Shared writes inside nested loops are rejected.
- Carried values must be absent or a proven invariant zero ordering token. Outer early exits, triangle emission, and unproven dependencies stay serial. Sample output is allowed with private scratch, but cannot be mixed with shared writes in one parallel region.
- The VM collects shared writes in an ordered, bounded private log and then applies them in input order. The proof caps the maximum log size using the fixed loop count and number of potential stores. Regions outside that proof remain serial. JIT workers write directly to disjoint cells and own separate scratch arrays and array tables.
- Scratch storage remains accounted for in the global cell limit after the region, including only allocations that actually executed. The budget also covers scratch across active workers. Near the limit, execution stays ordered so allocation failures occur through the original body. Zero-iteration loops and skipped conditional allocations allocate no scratch.
- JIT array pointers and lengths are compiler variables refreshed on allocation, including branches and reallocation. Every access retains bounds and negative/NaN-index checks.
- Single-definition constants from the unconditional FIR entry prefix remain constants in worker code; loads behind branches and changing loop/stream registers remain dynamic. Successful array allocations retain their exact finite-positive/truncated lengths in SSA, exposing fixed bounds to ordinary optimization.
- Resetting an array of the same length zeros its existing storage. Changing length retains the original exact-size allocation behavior and cell budget, without retaining oversized spare capacity.
- JIT min/max select existing operands for ordered unequal values. Equal operands, signed zeros, and NaNs retain the Rust fallback, including NaN payload behavior.
- Exact JIT cache keys include the shared-write and private-array proof metadata.

## Program changes

Mandelbulb computes the radius and escape condition before entering its spherical-power block. Tiny radii return the center directly, and escaped points do no trigonometry. Its inside/outside voxel fill is a proven parallel array map. Vertex deduplication, first-use vertex order, orientation and triangle assembly remain serial and unchanged.

Bifurcation computes each parameter's burn-in, tail, period and Lyapunov value in a parallel map with private orbit scratch allocated only after burn-in survives. Per-parameter column arrays retain tail values for surviving points. A serial pass restores those values, sorts periodic branches, emits samples and assigns mesh indices in native order. The real slice uses independent private scratch and ordered parallel output.

The compiler improvements apply to compatible existing graphs. The source-program layout changes are used when creating a fresh Advanced program; switch an existing preset to Built-in and back to Advanced to rebuild that layout. Save custom graph work before replacing its layout.

## Validation and measurement

The full native-equivalence checks exercise Auto, VM, Native JIT, serial VM and parallel VM, including all sample fields, statuses, row order and triangles. Mandelbulb coverage includes powers 2, 3, 5, 8 and 16, displaced centers, multiple extents, iteration caps through 64, and volume resolutions through 40. Bifurcation cases include several resolutions, iteration/sample counts, and both inclusion and exclusion of the real slice.

Synthetic tests cover zero/fractional/nondivisible counts, repeated stores, NaN payloads, signed zero, short/empty arrays, nested private loops, sample output, shared writes, rejected dependencies, global memory limits without large allocations, metadata refresh through branches and reallocation, and one/two/four worker threads.

Final full suite: **214 passed, 0 failed, 32 ignored** (`.scratch/mesh-verified-tests.txt`). Three final mode benchmarks also passed, after the full suite completed.

Performance evidence is in `mesh-performance-2026-10-27.md` and its companion JSON. The comparison uses three isolated release runs before and after, for all sixteen sources and all four modes. Warm execution and cold preparation are reported separately. Mandelbulb Advanced JIT improved from 154.319 to 63.892 ms (2.42x), versus 93.002 ms native after. Bifurcation improved from 24.510 to 14.914 ms (1.64x), versus 15.592 ms native after: approximately native parity, with a 4% measured lead that is within run-to-run noise. Bifurcation VM improved from 301.715 to 73.143 ms; Mandelbulb VM remains much slower than native at 2341.314 ms and its serial mesh phase is still an optimization target.

Parity claims apply to the measured default workloads, rather than every possible graph or parameter choice. Large loop-count/store-count combinations can exceed the conservative write-log proof and remain serial. Cold preparation increased: bifurcation 13.377 to 52.875 ms, Mandelbulb 136.894 to 153.416 ms. First-use latency is therefore distinct from the warm execution comparison.

Baseline logs: `.scratch/mesh-before-modes-{1,2,3}.txt`.
