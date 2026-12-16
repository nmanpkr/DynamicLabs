# Random-stream splitting performance, 2026-10-27

Median milliseconds from three independent release/offline, single-test-thread runs before and after this pass on the same busy Windows workstation. Lower is faster. Built-in, Simple, VM and Advanced app timings include generation plus XYZ mapping. The VM uses a prepared program; Advanced uses the normal app path with warm FIR/JIT caches. Drawing, dense pixel images, GPU rendering and exports are excluded.

All 16 sources were measured in both benchmarks, before and after. Each mode benchmark validates native sample counts, triangle lists and projected points outside the timing interval. Ratios below divide the medians; small timings and incidental changes on unaffected sources remain noisy.

## All modes

| Source | Built-in before / after | Simple before / after | Advanced VM before / after | Advanced JIT app before / after | Advanced speedup | After / native |
|---|---:|---:|---:|---:|---:|---:|
| MandelbrotBifurcation | 16.015 / 14.854 | 18.503 / 16.968 | 364.571 / 400.330 | 29.006 / 25.825 | 1.12x | 1.74x |
| SierpinskiTriangle | 3.048 / 3.579 | 5.447 / 2.897 | 49.996 / 7.239 | 10.149 / 1.675 | 6.06x | 0.47x |
| SierpinskiCarpet | 3.837 / 2.276 | 7.457 / 2.411 | 44.233 / 6.367 | 6.846 / 1.490 | 4.59x | 0.65x |
| Vicsek | 3.595 / 2.520 | 5.165 / 2.988 | 34.518 / 4.146 | 6.862 / 1.041 | 6.59x | 0.41x |
| CantorDust | 3.591 / 2.190 | 5.614 / 2.046 | 36.312 / 4.848 | 7.285 / 1.090 | 6.68x | 0.50x |
| KochSnowflake | 3.521 / 2.959 | 5.564 / 2.102 | 50.519 / 5.221 | 8.931 / 1.026 | 8.70x | 0.35x |
| Mandelbulb | 96.714 / 85.555 | 109.118 / 84.941 | 3061.480 / 3476.733 | 175.618 / 168.923 | 1.04x | 1.97x |
| MandelbulbOrbit | 0.015 / 0.011 | 0.020 / 0.006 | 0.092 / 0.077 | 0.029 / 0.013 | 2.23x | 1.18x |
| Mandelbrot | 4.312 / 4.297 | 5.490 / 3.890 | 14.726 / 10.430 | 5.921 / 2.368 | 2.50x | 0.55x |
| Julia | 3.374 / 2.770 | 6.169 / 2.728 | 9.808 / 7.721 | 5.767 / 2.458 | 2.35x | 0.89x |
| QuadraticOrbit | 0.006 / 0.003 | 0.014 / 0.003 | 0.032 / 0.013 | 0.017 / 0.004 | 4.25x | 1.33x |
| Zeta | 109.254 / 100.477 | 104.818 / 102.902 | 127.195 / 134.480 | 22.972 / 16.085 | 1.43x | 0.16x |
| ZetaPath | 0.847 / 0.640 | 0.724 / 0.617 | 1.379 / 1.309 | 0.531 / 0.390 | 1.36x | 0.61x |
| AdditiveZeta | 0.017 / 0.017 | 0.021 / 0.017 | 0.403 / 0.304 | 0.091 / 0.039 | 2.33x | 2.29x |
| Lissajous | 0.208 / 0.158 | 0.130 / 0.097 | 0.880 / 0.634 | 0.242 / 0.216 | 1.12x | 1.37x |
| Logistic | 3.859 / 2.927 | 5.451 / 4.420 | 6.842 / 4.313 | 7.938 / 3.827 | 2.07x | 1.31x |

## Generation-only and preparation costs

The generation-only benchmark excludes mapping and uses a prepared program. Preparation includes graph construction, FIR and machine-code compilation before execution; it is additional first-use cost, not a first-frame total.

| Source | Native after | VM before / after | Cached JIT before / after | Cold prepare before / after |
|---|---:|---:|---:|---:|
| MandelbrotBifurcation | 14.172 | 372.186 / 401.112 | 25.818 / 24.204 | 13.606 / 14.873 |
| SierpinskiTriangle | 3.307 | 41.822 / 7.172 | 6.949 / 2.119 | 1.833 / 2.035 |
| SierpinskiCarpet | 2.499 | 40.433 / 6.107 | 5.723 / 1.692 | 1.955 / 2.203 |
| Vicsek | 2.969 | 33.348 / 4.896 | 4.464 / 1.695 | 1.609 / 2.125 |
| CantorDust | 2.288 | 28.207 / 6.304 | 5.559 / 1.817 | 1.728 / 1.881 |
| KochSnowflake | 2.639 | 46.325 / 5.171 | 7.217 / 1.626 | 2.501 / 3.882 |
| Mandelbulb | 108.733 | 3107.074 / 3696.033 | 178.087 / 173.274 | 151.683 / 134.021 |
| MandelbulbOrbit | 0.029 | 0.098 / 0.070 | 0.073 / 0.030 | 1.427 / 1.357 |
| Mandelbrot | 4.078 | 12.035 / 12.171 | 5.150 / 2.768 | 2.585 / 2.334 |
| Julia | 2.977 | 6.676 / 7.509 | 4.418 / 2.733 | 3.337 / 1.711 |
| QuadraticOrbit | 0.005 | 0.016 / 0.013 | 0.005 / 0.010 | 1.336 / 1.060 |
| Zeta | 106.575 | 157.199 / 136.089 | 26.640 / 15.315 | 76.038 / 21.281 |
| ZetaPath | 0.692 | 1.789 / 1.341 | 0.662 / 0.653 | 75.234 / 20.047 |
| AdditiveZeta | 0.024 | 0.268 / 0.340 | 0.059 / 0.080 | 8.101 / 10.005 |
| Lissajous | 0.217 | 0.806 / 0.597 | 0.491 / 0.452 | 1.430 / 1.091 |
| Logistic | 3.146 | 7.187 / 3.809 | 5.181 / 4.439 | 1.733 / 1.300 |

## Implementation and exactness

- The compiler proves one loop-carried integer transformation from basic nodes. Wrapping affine maps use composition modulo 2^64; XOR/shift maps use GF(2) matrix composition. Fixed-count nested stream updates are folded into one per-point transformation. No source name or fixed LCG multiplier is recognized by the optimizer.
- Jump powers are shared across chunks. Each chunk starts at its exact serial seed, runs the original body, and joins rows in input order. The final carried seed is advanced by the total input iteration count, including filtered-out points.
- Dynamic draw counts, nonlinear state updates, extra carried values, outer early exits, arrays and triangle output remain serial. The 4D/5D sampler retains its accepted-count/early-exit behavior and is not split.
- JIT bodies write back only the declared stream state, rather than every temporary register. Sample buffers allocate lazily using a bounded chunk-size hint; the merged output reserves once when all parts succeed and fit the row limit.
- Direct field-to-XYZ mappings use one-pass projection for both Simple and Advanced. Editor column previews and nontrivial/connected-colour mappings keep the existing evaluator. Missing colour output no longer triggers an unnecessary graph evaluation.
- Full final suite: 202 passed, 0 failed, 32 ignored. Native comparisons now also compare serial VM, parallel VM and JIT, including full 160x160 chaos cases. Synthetic affine/XOR tests cover 1/2/4 threads, zero and nondivisible iteration counts, filters, final state, wrapping extremes, status preservation, rejection cases and jumps beyond 2^40.

Local evidence in the parent research workspace: .scratch/streams-before-{speed,modes}-{1,2,3}.txt, .scratch/streams-accepted-{speed,modes}-{1,2,3}.txt, .scratch/streams-accepted-tests.txt and .scratch/streams-accepted-build.txt. Individual measurements are in the companion JSON.
