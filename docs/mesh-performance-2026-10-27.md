# Mandelbulb and bifurcation performance, 2026-10-27

Median milliseconds from three independent release/offline, single-test-thread runs before and after this pass on the same Windows workstation. Each timing includes generation plus XYZ mapping; Advanced JIT uses the normal application path with warm FIR/JIT caches. Auto and Native JIT share this cached execution path. VM uses a prepared program. Drawing, GPU work, dense pixel rendering, exports, and cold compilation are excluded. Lower is faster; small differences and unaffected native timings remain noisy.

Built-in numerical algorithms and the Simple mapping path were unchanged in this pass. Their before/after differences reflect run-to-run load and allocation variation. Benchmarks verify sample counts, triangles and projected points outside the timed region; the full equivalence suite additionally compares every sample field and status through all three runners.

| Source | Built-in before / after | Simple before / after | Advanced VM before / after | Advanced JIT before / after | JIT speedup | JIT / native after |
|---|---:|---:|---:|---:|---:|---:|
| MandelbrotBifurcation | 13.769 / 15.592 | 16.173 / 19.699 | 301.715 / 73.143 | 24.510 / 14.914 | 1.64x | 0.96x |
| SierpinskiTriangle | 2.762 / 2.915 | 2.747 / 2.649 | 6.672 / 4.848 | 1.724 / 1.654 | 1.04x | 0.57x |
| SierpinskiCarpet | 2.829 / 3.067 | 2.710 / 2.222 | 5.294 / 5.062 | 1.212 / 1.171 | 1.04x | 0.38x |
| Vicsek | 2.959 / 2.821 | 2.731 / 2.365 | 4.387 / 3.896 | 1.447 / 1.920 | 0.75x | 0.68x |
| CantorDust | 2.910 / 2.551 | 2.354 / 2.603 | 4.419 / 3.766 | 1.334 / 1.512 | 0.88x | 0.59x |
| KochSnowflake | 2.778 / 2.176 | 2.158 / 2.072 | 5.147 / 5.014 | 1.101 / 1.779 | 0.62x | 0.82x |
| Mandelbulb | 89.832 / 93.002 | 85.635 / 89.565 | 2527.633 / 2341.314 | 154.319 / 63.892 | 2.42x | 0.69x |
| MandelbulbOrbit | 0.015 / 0.015 | 0.005 / 0.005 | 0.067 / 0.058 | 0.016 / 0.014 | 1.14x | 0.93x |
| Mandelbrot | 3.797 / 3.967 | 3.539 / 3.532 | 9.299 / 10.871 | 3.124 / 2.254 | 1.39x | 0.57x |
| Julia | 2.994 / 3.046 | 2.787 / 2.643 | 5.819 / 7.422 | 2.676 / 3.028 | 0.88x | 0.99x |
| QuadraticOrbit | 0.003 / 0.006 | 0.002 / 0.005 | 0.012 / 0.015 | 0.004 / 0.005 | 0.80x | 0.83x |
| Zeta | 101.963 / 109.318 | 101.011 / 107.605 | 104.607 / 138.588 | 13.972 / 17.196 | 0.81x | 0.16x |
| ZetaPath | 0.777 / 0.717 | 0.620 / 0.634 | 0.961 / 1.029 | 0.323 / 0.327 | 0.99x | 0.46x |
| AdditiveZeta | 0.017 / 0.017 | 0.016 / 0.017 | 0.260 / 0.271 | 0.041 / 0.039 | 1.05x | 2.29x |
| Lissajous | 0.178 / 0.181 | 0.088 / 0.096 | 0.581 / 0.563 | 0.206 / 0.212 | 0.97x | 1.17x |
| Logistic | 3.413 / 4.676 | 3.325 / 3.109 | 4.087 / 4.879 | 3.657 / 3.603 | 1.01x | 0.77x |

## Fastest measured mode now

| Source | Mode | ms |
|---|---|---:|
| MandelbrotBifurcation | Advanced JIT | 14.914 |
| SierpinskiTriangle | Advanced JIT | 1.654 |
| SierpinskiCarpet | Advanced JIT | 1.171 |
| Vicsek | Advanced JIT | 1.920 |
| CantorDust | Advanced JIT | 1.512 |
| KochSnowflake | Advanced JIT | 1.779 |
| Mandelbulb | Advanced JIT | 63.892 |
| MandelbulbOrbit | Simple | 0.005 |
| Mandelbrot | Advanced JIT | 2.254 |
| Julia | Simple | 2.643 |
| QuadraticOrbit | Advanced JIT | 0.005 |
| Zeta | Advanced JIT | 17.196 |
| ZetaPath | Advanced JIT | 0.327 |
| AdditiveZeta | Simple | 0.017 |
| Lissajous | Simple | 0.096 |
| Logistic | Simple | 3.109 |

## Cold preparation

Graph construction plus FIR/JIT preparation is a separate first-use cost, not included in warm execution above.

| Source | Before ms | After ms |
|---|---:|---:|
| MandelbrotBifurcation | 13.377 | 52.875 |
| Mandelbulb | 136.894 | 153.416 |

Implementation and verification details are in `mesh-compiler-review-2026-10-27.md`. Raw logs are `.scratch/mesh-before-modes-{1,2,3}.txt` and `.scratch/mesh-accepted-modes-{1,2,3}.txt`; the companion JSON retains every measurement.
