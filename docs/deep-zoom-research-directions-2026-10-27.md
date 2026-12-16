# Deep zoom: correctness fixes and research aimed at large gains

## Policy for the next phase

Stop tuning small constant-factor gains. A proposed new deep-zoom renderer should
demonstrate at least 5x end-to-end improvement on several genuinely difficult,
nonuniform views before being treated as a worthwhile replacement. This is a
proposed acceptance threshold, not a predicted result or mathematical guarantee.
Measure cold setup and warm rendering separately. Count actual scalar iterations,
shortcut evaluations, fallback work, and unresolved samples. Include preparation,
validation, colouring, and transfers in the final end-to-end measurement.

Deep zoom and high iteration count are distinct. Do not benchmark only easy
c=i views, flat exterior images, or all-unresolved frames. Use deep boundary,
high-period minibrot, and near-parabolic fixtures at 1e-30, 1e-100, 1e-1000 and
deeper where appropriate, with sufficient iteration budgets and independent checks.

## Correctness work completed

- GPU escape loop now reconstructs the final orbit state at the iteration cap.
  Previously a point escaping on its last permitted step could be reported bounded,
  with the previous step's radius and position. New tests use c=1 at caps 2, 3, 4.
- Mandelbrot GPU frames receive 8x8 CPU sample checks of escape counts/status,
  smooth values, and derivatives when requested. A detected disagreement rejects
  the whole GPU frame and falls through to CPU rendering. The known sensitive
  Seahorse frame now returns the same image as the CPU path in the regression test.
  This sampling is not a proof about untested pixels, and may cost performance.
  Raw float32 GPU arithmetic remains approximate; strict oracle comparisons use CPU.
- Stripe and interior-period layers use the CPU because the ordinary Mandelbrot
  shader does not supply their orbit channels. They are no longer silently absent.
- Distance and Slope layers request derivative data even with relief and edges off.
  Recolour-only detection also recognises when adding a layer needs recalculation.
- UI text no longer promises universal pixel identity or a fixed BLA speedup.
- Full release suite: 229 passed, 0 failed, 33 ignored. No microbenchmark tuning
  was performed in this correctness pass. Historical GPU timings predate the guard.

## 1. Periodic return maps and renormalization

For f_c(z)=z^2+c and a relevant period p, construct G_c=f_c^p locally. Evaluating a
compact approximation to G once can replace p ordinary iterations. Construct its
dependence on c as well as z so preparation is shared over a tile/view. A hierarchy
of nested minibrot domains could move between different return maps as an orbit
exits each domain. Retain an exact count of the original iterations represented.

This has strong prior art: NanoMB and chained bivariate super-series approximation.
It must not be presented as a new invention. Also, existing BLA implementations can
outperform older NanoMB methods, so porting NanoMB alone is not evidence of progress.

Potential new contribution: construct and validate domains automatically, carry
explicit remainder/roundoff enclosures, and switch representations without losing
accuracy at domain boundaries. That combination requires a broader novelty search.

Sources:
- https://mathr.co.uk/blog/2021-05-14_deep_zoom_theory_and_practice.html
- https://mathr.co.uk/kf/manual.html
- https://mathr.co.uk/kf/kf.html

## 2. Linearizing coordinates: collapse many returns at once

Near a suitable attracting or repelling periodic point, seek a local conjugacy
psi satisfying psi(G(z))=lambda*psi(z). Where the conjugacy is invertible and all
intermediate iterates stay in its valid domain:

    G^k(z) = psi^-1(lambda^k * psi(z)).

The attraction is that evaluating k returns need not cost k map evaluations.
Preparation, parameter dependence across pixels, inverse evaluation, branch choice,
conditioning, and certified domain-of-stay are the actual engineering problems.
The classical Koenigs theorem applies locally for 0<|lambda|!=1. It does not give a
global shortcut across arbitrary Mandelbrot boundary dynamics. Superattracting
points require a different normal form; near-neutral multipliers require care.

This mathematics is classical. A rendering implementation that builds these local
models cheaply across a parameter region and switches them reliably is the research
opportunity, not the existence of the coordinate transformation.

Primary mathematical reference:
- https://www.math.purdue.edu/~cowen/Downloads/LFmodel.pdf

## 3. Fatou coordinates: target slow parabolic passages

For an appropriate parabolic return map, a Fatou coordinate satisfies

    phi(G(z)) = phi(z)+1,
    G^k(z) = phi^-1(phi(z)+k).

Within a valid petal/domain, many iterations become an addition and two coordinate
evaluations. A renderer could find the entry into a slow passage, calculate an
admissible transit length, jump, and resume the ordinary orbit near its exit.
Near-parabolic parameter families require suitable unfolding coordinates and
matching between sectors; applying the exact-parabolic formula blindly is wrong.

This is a plausible high-payoff target precisely where near-neutral dynamics make
long dwells expensive. It is also higher-risk: useful numerical Fatou expansions
can be asymptotic, their inverses have restricted domains, and truncation error and
entry/exit choices need control. Existing theoretical algorithms and numerical
work are precedent, not proof of a fast production Mandelbrot renderer.

Sources:
- https://www.math.utoronto.ca/graduate/Dudko-thesis.pdf
- https://arxiv.org/abs/1307.8093
- https://www.math.kyoto-u.ac.jp/~inou/pararenorm/near-parab.html

## 4. Certify regions rather than iterate every interior pixel

Use attracting-cycle searches plus interval/ball methods to certify parameter
tiles inside a hyperbolic component. A successful certificate can eliminate their
per-pixel escape-to-cap work. Subdivide inconclusive tiles, especially near thin
boundary structure. Exterior membership by itself does not determine the desired
escape-time colour, derivative, stripe, or trap fields; those outputs still need
separate controlled evaluation.

An example of newer related research is Burr, Hauenstein and Lee (2026), "Certified
surface approximations using the interval Krawczyk test". Its certificate-driven
subdivision strategy is worth investigating for parameter families and local model
domains. Their paper concerns analytic zero sets/surfaces; adapting it to Mandelbrot
dynamics is our proposed transfer, not a result established by that paper.

Sources:
- https://mathr.co.uk/blog/2014-11-02_practical_interior_distance_rendering.html
- https://arxiv.org/abs/2602.07718
- https://github.com/klee669/certified_surface_approximations

## Recommended experiment

Investigate an adaptive collection of local dynamical coordinates: periodic return
maps first, then Koenigs/Fatou fast-forwarding in their applicable domains, with
certificates for interior regions and ordinary perturbation as the boundary fallback.
The candidate originality lies in automatic construction, parameter sharing,
domain validation, and accurate transitions. Novelty and speed are unproved.

The first prototype should be narrow: one high-period neighbourhood and one
near-parabolic bottleneck, instrumented to show how much work the current BLA
actually performs. Reject it if setup/fallback consumes the gain, if only a trivial
fixture wins, or if it needs looser correctness tolerances. A p-iteration return map
alone does not establish an improvement over BLA, which already skips long blocks.

Proof/validation obligations include preserving intermediate escape and rebasing
conditions, original iteration counts, parameter offsets at depth, derivatives and
all requested orbit observables. Compare against high-precision direct orbits at
entry/exit and across chart transitions, with no lost filaments or false interiors.
Finite iterates have degree 2^N in z, so naively expanding an exact global f^N is
not a compact solution. The useful opportunity is a locally valid representation
whose construction and evaluation are amortized over many pixels and frames.
