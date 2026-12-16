# Koenigs / Fatou fast-forward prototype

This is a test-only CPU research prototype. It changes no saved panel settings,
production renderer selection, node runner, GPU shader, or application default.
The 5x target applies to complete rendering, not just a shortcut microbenchmark.
Results for a narrow family of exterior cusp views do not establish that target
for arbitrary deep boundary views or high-period minibrots.

## Implemented

`src/normal_form_research.rs` contains two experiments:

* A degree-31 inverse Koenigs series for the local quadratic map
  `w' = lambda*w + w^2`. Its coefficients satisfy
  `a_n = sum(a_j*a_(n-j))/(lambda^n-lambda)`.
  Newton inversion maps the initial state to the linearizing coordinate;
  multiplication by `lambda^k` replaces k local steps. Tests cover three
  repelling multipliers and initial magnitudes 1e-20, 1e-100, and 1e-250.
  Near-neutral multipliers are rejected. This is a local-map test, not a
  general Mandelbrot periodic-return-map implementation.
* An unfolded, approximate Fatou/Abel coordinate for the ordinary Mandelbrot
  cusp: with `y=z-1/2` and `epsilon=c-1/4`,
  `y'=y+y^2+epsilon`. For `s=sqrt(epsilon)`, the approximation is
  `Phi(y)=(1/s+s/3)*atan(y/s)+log(y^2+epsilon)/2-y/2`.
  A jump solves `Phi(y_new)=Phi(y)+k` by Newton iteration. The derivative
  propagates by implicit differentiation, including dependence on epsilon.
  Integer k retains the original escape iteration convention.

The coordinate follows by cancelling terms in the Abel defect, giving
`Phi'=1/g+g'/(2g)-(g'^2/g+g'')/12`, `g=y^2+epsilon`.
An initial coefficient sign error was caught by the independent oracle and
corrected before recording accepted measurements. The accuracy thresholds
were not relaxed.

The Fatou prototype is restricted to a small sector around the real exterior
cusp, epsilon real part 1e-12 to 2e-8, imaginary magnitude at most
`0.5*Re(epsilon)^(3/2)`, and a small local entry/exit domain. It performs ordinary
iteration before entry and after exit. Residual and domain checks can reject a
jump, in which case the orbit continues by scalar iteration. These are numerical
guards, not rigorous bounds on truncation, sector transitions, or roundoff.

## Measurement and verification

The production perturbation loop has a const-generic profiling variant that
counts loop visits, shortcut calls, represented iterations, and rebases. Ordinary
render calls instantiate profiling as false, eliminating the counter code.
Counters are thread-local; the profiling test measures individual pixel loops
separately from multithreaded complete-frame timings.

Complete cusp comparisons use 48x32 frames, four CPU workers, one sample per
pixel, relief 0.4 (derivatives required), a 2,000,000 iteration cap, and the same
production field-colouring routine. Both setup and field/image allocation are
timed. The baseline is the production perturbation renderer with BLA enabled.
A second baseline uses the identical shifted-coordinate frame routine with the
Fatou jump disabled; this separates algebraic skipping from representation and
implementation savings. Each case has one warm-up and three measured rounds;
reported values are medians, not best times. Small images and a busy desktop
limit extrapolation to interactive HD rendering.

The comparison asserts nonuniform images and escaped samples, checks every
pixel's smooth value, direction and distance estimate, and compares colours.
The independent arbitrary-precision oracle uses eight 64-bit limbs (512-bit
mantissa) and no shortcut. Its derivative is accumulated in f64 along that
high-precision orbit. Nine probes cover epsilon 1e-8, 1e-10 and 5e-12 and both
signs of a complex offset. Escape counts must match exactly; smooth values and
relative derivative errors must each remain below 1e-6.

Hard-view profiling also includes Seahorse, non-symmetric Misiurewicz targets at
1e-100 and 1e-280, an extended-range target at 1e-1000, and a discovered high-period
minibrot. Deep Misiurewicz targets use high-precision refined decimal centres,
not rounded coordinates that miss the feature at the requested zoom.

## Scope of the result

Final CPU timings (milliseconds; 48x32, four workers, relief enabled):

| Centre (real c) | Span | Production + BLA | Shifted scalar | Fatou prototype | vs production | vs shifted scalar |
|---|---:|---:|---:|---:|---:|---:|
| 0.25000001 | 1e-12 | 143.171 | 41.605 | 7.094 | 20.18x | 5.86x |
| 0.2500000001 | 1e-15 | 1609.236 | 427.312 | 25.734 | 62.53x | 16.61x |
| 0.25000000001 | 4e-17 | 4577.368 | 1344.246 | 71.125 | 64.36x | 18.90x |

Every one of the 4,608 distinct frame pixels matched the production image
exactly in all rounds, with smooth-field differences below 3.35e-7,
direction differences at most 5.97e-8, and relative distance-estimate differences
below 1.20e-7. The nine independent 512-bit probes had exact escape counts,
smooth errors below 3.65e-7, and relative derivative errors below 4.61e-7.
The longest probe skipped 1,332,576 of 1,404,961 original iterations in one jump.
These are finite numerical checks, not rigorous error certification.

The scalar baseline is important: production/representation savings alone do
not account for the gain. The accepted chart still exceeds 5x against the faster
baseline on all three tested cases. Nevertheless these are three scales of the
same analytically known cusp, not three unrelated deep fractal structures.

Hard-view production baselines (no new applicable normal-form chart):

| View | Size | Cold frame, ms | Profile finding |
|---|---|---:|---|
| Seahorse, span 2e-15 | 96x64 | 347.245 | 6,304,624 loop visits / 384 probes; no BLA jumps |
| Refined M(4,1), span 1e-100 | 96x64 | 8.416 | BLA: 314,632 visits reduced to 54,624 |
| Refined M(4,1), span 1e-280 | 96x64 | 11.572 | BLA: 875,261 visits reduced to 55,221 |
| Refined M(4,1), span 1e-1000 | 48x32 | 87.764 | Reference ~96 ms; 5,913 initial steps skipped |
| Period-998 minibrot, span 2.504e-15 | 48x32 | 120.960 | Escapes 4,988–38,961; 236/1,536 unresolved |

The 1e-1000 cached-reference renders took 1.458 and 1.867 ms after the first
build; the period-998 cached renders took 43.618 and 46.052 ms. That reuse is
existing functionality and is not credited to the new normal forms. The high
period and Seahorse cases remain research targets; the universal 5x goal is
unmet. For ordinary cusp cases the actual bottleneck is iteration count rather
than arbitrary-precision coordinate depth alone.

The classical conjugacies are prior art. This implementation does not claim new
mathematics, certified charts, or a universal 5x renderer. No GPU version is
implemented or timed as an accelerated path. The independent oracle checks a
finite sample; identical tested colours do not prove correctness elsewhere.

The difficult next step is automatically finding and constructing parameterized
high-period return maps, keeping their intermediate orbits inside valid domains,
and building reliable chart/error bounds. The ordinary cusp prototype avoids
those problems because its change of coordinates is known analytically. Its
speedup cannot be applied to Seahorse simply by selecting another chart.

Sources:

* Cowen and MacCluer, [Schroeder's Equation in Several Variables](https://www.math.purdue.edu/~cowen/Downloads/LFmodel.pdf), background on Koenigs linearization.
* Dudko and Sauzin, [The resurgent character of the Fatou coordinates of a simple parabolic germ](https://arxiv.org/abs/1307.8093), parabolic coordinate theory; not a claim that the finite approximation above is certified.
* mathr, [Deep zoom theory and practice](https://mathr.co.uk/blog/2021-05-14_deep_zoom_theory_and_practice.html), perturbation and series/return-map prior art.

Reproduce from the repository root with the release/offline test wrapper:

```
desktop\test.bat normal_form_research -- --include-ignored --nocapture --test-threads=1
desktop\test.bat
```

Raw logs are retained under `.scratch/normal-form-*.txt`. Accepted measurements
and source hashes are recorded in `normal-form-research-2026-10-28.json`.
Final verification: all five research tests passed (including the four explicitly
enabled slow tests); full release suite 230 passed, 0 failed, 37 ignored.
