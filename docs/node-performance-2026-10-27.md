# Node mode performance, 2026-10-27

Median milliseconds from three separate release/offline runs, one test thread. Default source settings on the same busy Windows workstation. Lower is faster. CPU point generation plus XYZ mapping; drawing, dense pixel images, GPU rendering and exports are excluded.

Built-in and Simple use the native generator. VM and prepared JIT execute a prepared Advanced program and map its output. Advanced uses the normal app generation path with warm FIR/JIT caches, then maps the output. Cold prepare is additional graph construction, FIR compilation and JIT compilation before execution; it is not the first-frame total.

Each timed mode is checked against native sample counts, triangles and mapped points outside its timing interval. Native/VM/JIT correctness tests run separately.

| Source | Built-in | Simple | Advanced VM | Prepared JIT | Advanced (app) | Cold prepare |
|---|---:|---:|---:|---:|---:|---:|
| MandelbrotBifurcation | 16.846 | 20.688 | 412.336 | 30.778 | 32.843 | 16.430 |
| SierpinskiTriangle | 4.074 | 6.070 | 48.687 | 10.106 | 10.342 | 2.490 |
| SierpinskiCarpet | 3.386 | 6.080 | 48.147 | 9.082 | 10.448 | 2.551 |
| Vicsek | 4.018 | 7.129 | 44.410 | 8.700 | 8.269 | 2.700 |
| CantorDust | 3.576 | 5.883 | 35.404 | 8.330 | 6.672 | 2.360 |
| KochSnowflake | 2.934 | 5.578 | 63.064 | 8.927 | 11.046 | 3.465 |
| Mandelbulb | 103.040 | 111.475 | 3348.625 | 193.126 | 187.441 | 189.608 |
| MandelbulbOrbit | 0.018 | 0.028 | 0.150 | 0.050 | 0.048 | 2.406 |
| Mandelbrot | 4.513 | 7.579 | 18.305 | 7.625 | 6.912 | 3.393 |
| Julia | 3.905 | 5.766 | 11.651 | 6.212 | 6.265 | 3.182 |
| QuadraticOrbit | 0.003 | 0.012 | 0.052 | 0.032 | 0.034 | 1.273 |
| Zeta | 119.127 | 121.969 | 149.811 | 31.096 | 29.507 | 90.163 |
| ZetaPath | 0.810 | 0.736 | 1.546 | 0.717 | 0.770 | 89.438 |
| AdditiveZeta | 0.017 | 0.023 | 0.373 | 0.129 | 0.104 | 10.003 |
| Lissajous | 0.190 | 0.200 | 0.885 | 0.592 | 0.327 | 1.409 |
| Logistic | 3.906 | 7.739 | 9.442 | 8.317 | 8.231 | 2.350 |

## Generation-only comparison

The existing node_program_speed benchmark excludes XYZ mapping. Before is the start of this review pass, after the previous cache-key/context-reuse changes. First run follows the app policy of starting in the VM while JIT compilation runs; tiny jobs may finish before compilation. It is not a synchronous cold JIT measurement. These short measurements remain noisy and do not establish native-speed parity at every setting.

| Source | Cached before | Cached after | VM after | First run after |
|---|---:|---:|---:|---:|
| MandelbrotBifurcation | 25.707 | 27.657 | 433.003 | 40.874 |
| SierpinskiTriangle | 7.950 | 7.594 | 48.938 | 10.125 |
| SierpinskiCarpet | 6.269 | 6.384 | 47.617 | 8.033 |
| Vicsek | 5.700 | 5.927 | 35.988 | 8.402 |
| CantorDust | 6.615 | 6.511 | 32.600 | 8.724 |
| KochSnowflake | 7.622 | 7.349 | 59.441 | 10.342 |
| Mandelbulb | 198.809 | 190.716 | 3515.262 | 367.774 |
| MandelbulbOrbit | 0.071 | 0.080 | 0.096 | 0.226 |
| Mandelbrot | 5.616 | 5.550 | 17.588 | 17.637 |
| Julia | 4.909 | 5.485 | 11.925 | 10.277 |
| QuadraticOrbit | 0.006 | 0.014 | 0.017 | 0.091 |
| Zeta | 28.850 | 28.921 | 158.084 | 168.257 |
| ZetaPath | 0.626 | 1.063 | 1.686 | 1.751 |
| AdditiveZeta | 0.072 | 0.061 | 0.657 | 0.420 |
| Lissajous | 0.549 | 0.590 | 0.992 | 0.670 |
| Logistic | 6.366 | 6.820 | 6.811 | 6.937 |

Validation: 197 active tests passed, 0 failed, 32 opt-in tests ignored. All six final benchmark runs passed separately. The updated guide parser/link test also passed. Individual runs are in node-performance-2026-10-27.json; the implementation review is in compiler-review-2026-10-27.md.

Local raw logs in the parent research workspace: .scratch/emit-before-{1,2,3}.txt, .scratch/accepted-speed-{1,2,3}.txt, .scratch/accepted-modes-{1,2,3}.txt, .scratch/compiler-accepted-tests.txt and .scratch/compiler-accepted-build.txt.
