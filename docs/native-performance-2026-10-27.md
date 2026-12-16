# Native Mandelbulb and bifurcation performance, 2026-10-27

Median milliseconds from three independent release/offline, single-test-thread runs before and after this pass on the same Windows workstation. Each timing includes generation plus XYZ mapping; Advanced JIT uses the normal application path with warm FIR/JIT caches. Auto and Native JIT share this cached execution path. VM uses a prepared program. Drawing, GPU work, dense pixel rendering, exports, and cold compilation are excluded. Lower is faster; small differences and unaffected native timings remain noisy.

Built-in Mandelbulb and bifurcation now use ordered parallel evaluation and more compact mesh data structures. Simple automatically uses those optimized native generators. Advanced VM/JIT programs were unchanged in this pass; variation in their timings is not an algorithm improvement. Benchmarks verify sample counts, triangles and projected points outside the timed region. The full suite also checks every sample bit and status against the frozen old serial native implementations and all three node runners.

| Source | Built-in before / after | Simple before / after | Advanced VM before / after | Advanced JIT before / after | Built-in speedup | JIT / native after |
|---|---:|---:|---:|---:|---:|---:|
| MandelbrotBifurcation | 14.076 / 4.876 | 17.131 / 6.032 | 79.055 / 80.602 | 13.789 / 15.435 | 2.89x | 3.17x |
| SierpinskiTriangle | 2.781 / 2.208 | 2.880 / 2.732 | 5.941 / 7.262 | 1.906 / 2.439 | 1.26x | 1.10x |
| SierpinskiCarpet | 2.631 / 2.270 | 2.737 / 2.342 | 5.026 / 5.560 | 1.382 / 1.674 | 1.16x | 0.74x |
| Vicsek | 3.689 / 3.243 | 2.337 / 2.026 | 4.061 / 4.746 | 1.647 / 1.223 | 1.14x | 0.38x |
| CantorDust | 2.495 / 2.005 | 2.545 / 2.163 | 5.176 / 4.904 | 1.315 / 1.317 | 1.24x | 0.66x |
| KochSnowflake | 2.362 / 2.084 | 2.794 / 2.087 | 4.764 / 5.620 | 1.216 / 1.113 | 1.13x | 0.53x |
| Mandelbulb | 93.992 / 14.195 | 90.307 / 15.743 | 2272.055 / 2725.251 | 59.410 / 65.726 | 6.62x | 4.63x |
| MandelbulbOrbit | 0.014 / 0.027 | 0.004 / 0.007 | 0.074 / 0.099 | 0.013 / 0.020 | 0.52x | 0.74x |
| Mandelbrot | 3.708 / 3.927 | 3.355 / 3.910 | 9.393 / 11.136 | 2.574 / 3.345 | 0.94x | 0.85x |
| Julia | 3.280 / 2.948 | 3.387 / 2.686 | 6.142 / 6.879 | 2.786 / 2.515 | 1.11x | 0.85x |
| QuadraticOrbit | 0.003 / 0.003 | 0.003 / 0.002 | 0.016 / 0.019 | 0.009 / 0.004 | 1.00x | 1.33x |
| Zeta | 101.394 / 110.432 | 100.546 / 109.169 | 116.774 / 125.417 | 15.688 / 16.459 | 0.92x | 0.15x |
| ZetaPath | 0.623 / 0.648 | 0.612 / 0.648 | 0.965 / 1.234 | 0.268 / 0.289 | 0.96x | 0.45x |
| AdditiveZeta | 0.017 / 0.017 | 0.016 / 0.017 | 0.330 / 0.396 | 0.037 / 0.043 | 1.00x | 2.53x |
| Lissajous | 0.159 / 0.163 | 0.088 / 0.089 | 0.626 / 0.658 | 0.190 / 0.227 | 0.98x | 1.39x |
| Logistic | 3.155 / 3.296 | 2.431 / 2.941 | 3.750 / 3.947 | 3.707 / 3.831 | 0.96x | 1.16x |

## Fastest measured mode now

| Source | Mode | ms |
|---|---|---:|
| MandelbrotBifurcation | Built-in | 4.876 |
| SierpinskiTriangle | Built-in | 2.208 |
| SierpinskiCarpet | Advanced JIT | 1.674 |
| Vicsek | Advanced JIT | 1.223 |
| CantorDust | Advanced JIT | 1.317 |
| KochSnowflake | Advanced JIT | 1.113 |
| Mandelbulb | Built-in | 14.195 |
| MandelbulbOrbit | Simple | 0.007 |
| Mandelbrot | Advanced JIT | 3.345 |
| Julia | Advanced JIT | 2.515 |
| QuadraticOrbit | Simple | 0.002 |
| Zeta | Advanced JIT | 16.459 |
| ZetaPath | Advanced JIT | 0.289 |
| AdditiveZeta | Simple | 0.017 |
| Lissajous | Simple | 0.089 |
| Logistic | Simple | 2.941 |

## Cold preparation

Graph construction plus FIR/JIT preparation is a separate first-use cost, not included in warm execution above.

| Source | Before ms | After ms |
|---|---:|---:|
| MandelbrotBifurcation | 51.992 | 53.090 |
| Mandelbulb | 149.910 | 153.726 |

Implementation and verification details are in `native-optimization-2026-10-27.md`. Raw logs are `.scratch/native-before-modes-{1,2,3}.txt` and `.scratch/native-accepted-modes-{1,2,3}.txt`; the companion JSON retains every measurement.
