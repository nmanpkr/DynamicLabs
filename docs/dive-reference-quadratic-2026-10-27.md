# Dive reference reuse and quadratic shortcuts — 2026-10-27

Historical timing report: the later standing-correctness pass adds GPU quality
checks and CPU fallback, so these GPU figures are not timings of the current path.

## Research direction

Potential future work: jointly adapt approximation order, image tile size, and reference
reuse duration using an error budget tied to pixel spacing and output sensitivity.
Taylor models from validated numerics motivate keeping a polynomial and a remainder
bound together. This is a research proposal, not an established new algorithm or a
claim of novelty. Higher-order shortcuts, reference reuse, and pixel-space backward
error all have prior art.

Primary references:

- https://mathr.co.uk/tmp/mandelbla.pdf — bivariate composition and backward error.
- https://mathr.co.uk/blog/2022-02-21_deep_zoom_theory_and_practice_again.html — rebasing/BLA.
- https://github.com/Desarso/mandelbrot-webgpu — second-order rendering precedent.
- https://github.com/mattsaccount364/FractalShark — reference acceleration/compression.

## Implementation

Each cached or live Dive owns one ReferenceCache, reserving arbitrary-precision limbs for its
deepest frame, in either zoom direction. Centre, insufficient precision, and higher
iteration caps invalidate it. Cancellation does not publish a partial reference.
Reduced caps are sliced appropriately. No global cache or unbounded reference list.

CPU linear/quadratic tables and uploaded GPU quadratic tables may be reused on
narrower domains. They rebuild when the parameter radius grows, or shrinks by more
than 4x so a stale conservative domain does not impair a long dive. CPU tables
also key on orbit length and approximation mode. Reference replacement clears them.

Quadratic maps retain total degree two in `(w, dc)`. Composition uses positive
coefficient majorants for omitted terms and conservative input domains. Floating-point
roundoff is not certified by that bound. Shading uses both partial derivatives of
the quadratic polynomial. CPU prefers a quadratic shortcut only when its skip is
more than four times the available linear skip. Invalid domains use linear/plain
perturbation. CPU extended-range rendering below span 1e-280 retains its old method.

GPU uses float32 coefficients built around its float32 reference samples. A tested
depth gate (span <= 1e-18) retains the old loop in wider sensitive views. This gate
is empirical, not a proof of accuracy at every deep coordinate. The existing GPU
span floor of 1e-30 is unchanged. GPU table buffers are scoped to a Dive reference.

Reference reuse is automatic during Dive. Quadratic skipping is opt-in in the Pixel
image controls because its gains depend on the view and small frames can regress.
Turning BLA off uses ordinary
perturbation (with series also off). Fixed-centre reference reuse applies to both cached
and live Dive, including coarse previews. General exports retain their existing path.

## Validation and limitations

CPU raw probes compare escape iteration/status, smooth counts and derivatives with
ordinary perturbation; a subset also runs independent arbitrary-precision orbits
with three extra guard limbs and a different multiplication formula. Image tests
check classification, smooth-field tolerance 0.001, and shaded pixels within one
channel level. These are tolerance comparisons, not universal bit identity.

Reuse tests cover zooming in/out across precision boundaries, changed centres,
higher/lower iteration caps, cancellation, and extended-range spans through 1e-400.

An existing GPU limitation was exposed: at the sensitive Seahorse fixture (span
1e-12, 8000 iterations), ordinary float32 GPU escape counts agree with CPU on
861/960 probes. The new path stays off there and preserves the original results.
At c=i, span 1e-28, quadratic GPU/plain GPU/CPU agree on all 960 escape counts.
Broader test details and timings are in the accompanying raw logs.

## Timing method

Original source baseline: `.scratch/dive-accel-before.txt` (workspace root),
160x90, four frames, CPU four workers, RTX 2060, median of three timed runs
after one warmup. CPU: Seahorse 361.459 ms, Misiurewicz 25.572 ms, deep tip
16.834 ms. GPU: 67.133 / 34.068 / 28.125 ms respectively.

Final comparison uses the previous linear algorithm in the same build, with and
without reference reuse, versus quadratic plus reuse. Four frames narrow by 0.45
decades total. One warmup and seven timed rounds rotate mode order, at 320x180.
All sequences require escaped samples; reuse sequences assert one reference build
and three hits. Setup, tables, GPU uploads/readback, colouring and image creation
are included. GPU creation is warmed up. The desktop has other running graphics
applications; GPU contention and thermal/clock variation remain uncontrolled.

## Final measurements

Milliseconds for a complete four-frame sequence, 320x180. "Previous" is linear
shortcuts with fresh references; all three modes are interleaved in the same build.
The standalone original-build baseline above is a separate 160x90 measurement.

| Backend / view | Previous | Reuse (automatic) | Reuse + quadratic (opt-in) |
| --- | ---: | ---: | ---: |
| CPU / Seahorse | 1329.149 | 1308.845 | 1297.371 |
| CPU / Misiurewicz | 88.846 | 90.521 | 79.265 |
| CPU / deep tip | 55.357 | 52.703 | 54.455 |
| GPU / Seahorse | 113.618 | 99.469 | 101.428 |
| GPU / Misiurewicz | 72.746 | 77.704 | 72.925 |
| GPU / deep tip | 67.870 | 77.151 | 68.824 |

The strongest repeatable CPU benefit is the Misiurewicz fixture: about 10.8% less
time versus fresh-reference linear rendering. Reference construction is cheap in
these fixtures, so reuse alone provides modest or noise-level improvements.
Quadratic GPU execution is gated off for the first two views; differences there
are reuse/measurement variability, not gains from new GPU mathematics. No reliable
end-to-end GPU quadratic speedup is demonstrated. Several Dynamics Lab instances
and other graphics applications were open; no user sessions were closed for tests.

Small frames can regress: at 160x90, the deep-tip CPU sequence is 13.594 ms previous,
14.298 ms with reuse, and 16.926 ms with quadratic plus reuse. This is why quadratic
is an opt-in experiment rather than the default. All per-run samples, including
the original baseline and final measurements at both resolutions, are in the JSON.

Final logs (workspace root):

- `.scratch/dive-accel-full-tests.txt`: full release suite.
- `.scratch/dive-accel-accuracy-final.txt`: detailed numerical comparisons.
- `.scratch/dive-accel-final-160.txt` and `.scratch/dive-accel-final-320.txt`: timings.
- `.scratch/dive-accel-build.txt`: application build.

Accuracy: 400 raw CPU probes match plain escape counts/status, with smooth/derivative
tolerances 1e-6. Sixty independent high-precision escape counts match. The image
fixtures retain classification on all 10,240 samples; 10,236 smooth values differ
by less than 0.001. At least 99.5% of shaded pixels in each fixture differ by at
most one channel level. GPU new/old escape counts agree on all 3,840 probes; the
three tested deeper views also match CPU on all 2,880 probes. The wider Seahorse
view retains the existing 861/960 GPU/CPU agreement, with quadratic disabled.

Final validation: 226 release tests passed, 0 failed, 33 ignored. The release
application built successfully. Existing dead-code warnings remain (22).

Remaining work: tighter roundoff-aware enclosures, more difficult deep boundary
fixtures, and GPU profiling of computation versus readback/CPU colour conversion.
These results do not establish a novel algorithm, certified floating-point error,
or a universal speedup.
