# Credits and sources

These credits acknowledge mathematical ideas, algorithms, and software references.
They do not claim that Dynamics Lab invented those methods or that the credited
researchers endorse it. A citation does not authorize copying source code, prose,
figures, or presets. Incorporated third-party material must retain its own terms;
see `THIRD_PARTY_NOTICES.md`. Historical source provenance still needs maintainer
confirmation as described in `RELEASE_AUDIT.md`.

## Foundations

- **Quadratic complex dynamics, Julia and Fatou sets**: Gaston Julia and Pierre
  Fatou; the **Mandelbrot set and fractal geometry**: Benoit Mandelbrot. The icon
  is our app's rendering of a period-3 minibrot, not externally sourced artwork.
  See the [AMS complex dynamics primer](https://www.ams.org/bookstore/pspdf/hmath-38-prev.pdf).
- **Analytic continuation and the zeta function**: Bernhard Riemann, building
  on Leonhard Euler's work. Numerical evaluation uses the classical
  **Euler-Maclaurin formula**, associated with Euler and Colin Maclaurin.
- **Iteration and root finding**: Isaac Newton; numerical differentiation,
  cycle multipliers, and continuation use standard methods from numerical
  analysis and dynamical systems, not new mathematical results.
- **Lissajous curves**: Jules Antoine Lissajous; **logistic dynamics**: the
  classical logistic map and the work of Robert May and Mitchell Feigenbaum
  on nonlinear dynamics and period doubling.

## Deep-zoom rendering

The [perturbation reference](https://www.mathr.co.uk/web/m-perturbation.html)
and [deep-zoom notes](https://mathr.co.uk/web/deep-zoom.html) by Claude
Heiland-Allen provide links and formulations for the methods below.

- **Perturbation theory for the Mandelbrot set**: K. I. Martin, *SuperFractalThing* (2013),
  popularised computing one high-precision reference orbit and per-pixel deltas in low precision.
- **Rebasing and bilinear approximation (BLA)**: Zhuoran (fractalforums.org, 2021), with the
  formulation used by Fraktaler 3 and Imagina; "Zhuoran rebasing" in the code.
- **Series approximation**: Kalles Fraktaler (Karl Runmo, later maintained by Claude
  Heiland-Allen) and the fractalforums community.
- **Second-order bivariate shortcuts**: independently implemented Taylor composition,
  with mathematical precedent in Claude Heiland-Allen's
  [BLA remainder notes](https://mathr.co.uk/tmp/mandelbla.pdf) and the
  [mandelbrot-webgpu renderer](https://github.com/Desarso/mandelbrot-webgpu).
  The truncation majorant is not a proof of total floating-point error or original research.
- **Glitch-free deep zoom practice, extended-exponent arithmetic, interior and period detection
  (atom domains, Newton for nuclei and Misiurewicz points, minibrot size estimates)**:
  Claude Heiland-Allen's articles and *mandelbrot-numerics* / *mandelbrot-perturbator*
  (mathr.co.uk), and Robert Munafo's Encyclopedia of the Mandelbrot Set (mrob.com).
- **Location formats**: Kalles Fraktaler `.kfr` and Fraktaler 3 `.toml` (compatibility only).

## Exterior mathematics

- **Böttcher coordinate, external angles and potential, connectedness of M**: A. Douady and
  J. H. Hubbard, *Étude dynamique des polynômes complexes* (Orsay notes, 1984–85).
- **External ray tracing ("ray-in" Newton)**: the method described by Claude Heiland-Allen
  (mandelbrot-numerics) and in T. Kawahira's work on drawing external rays.
- **Distance estimation**: Milnor and Thurston; the exterior DE as popularised by
  J. Milnor, *Dynamics in One Complex Variable*, and fractal-rendering literature.
- **Jungreis–Ewing–Schleicher series** (referenced, not yet implemented): I. Jungreis (1985);
  J. Ewing and D. Schleicher.

## Colouring

- **Smooth (continuous) escape count**: widely used; see L. Linas Vepstas, *Renormalizing the
  Mandelbrot Escape* and the potential-based derivation from Douady–Hubbard.
- **Stripe average**: Jussi Härkönen, *On Smooth Fractal Coloring Techniques* (2007).
- **Triangle Inequality Average (TIA)**: Kerry Mitchell (Ultra Fractal formula database).
- **Curvature average, binary decomposition, orbit traps**: Ultra Fractal (Frederik Slijkerman)
  community colourings and Fractint documentation.
- **Histogram colouring and density estimation for flames**: Scott Draves and Erik Reckase,
  *The Fractal Flame Algorithm* (flam3); the variations (sinusoidal, spherical, swirl,
  horseshoe, polar) follow that paper.

## Other fractals and systems

- **Buddhabrot**: Melinda Green (1993); Metropolis–Hastings sampling for zoomed views:
  Alexander Boswell.
- **Markus–Lyapunov fractals**: Mario Markus (1990).
- **Mandelbox**: Tom Lowe (2010); **Mandelbulb**: Daniel White and Paul Nylander (2009);
  distance-estimated ray marching as in Mandelbulber and Fragmentarium (Mikael Hvidtfeldt
  Christensen).
- **Koch snowflake, Sierpinski triangle and carpet, Vicsek, Cantor dust, Barnsley fern,
  Heighway dragon, Lévy C curve**: classical constructions (Koch 1904, Sierpiński 1915–16,
  Barnsley 1988, Heighway/Harter/Banks, Lévy 1938). The 7-copy self-similar tiling of the Koch
  snowflake is a standard result.
- **Additive zeta family**: Chris King, *Fractal Geography of the Riemann Zeta
  Function: Part I* (2012), [preprint](https://arxiv.org/abs/1103.5274).
  Visual resemblance is not a proof of equivalence to quadratic dynamics.
- **Zeta fractal background**: S. C. Woon,
  [Fractals of the Julia and Mandelbrot sets of the Riemann Zeta Function](https://arxiv.org/abs/chao-dyn/9812031).

Separate Python research and its third-party reference checkouts are not part
of this Rust repository; this credit list does not grant redistribution rights
to those local research materials.

## Audio

- **Onset (beat) detection** by spectral flux with adaptive thresholds: standard
  music-information-retrieval practice (e.g. Bello et al., *A Tutorial on Onset Detection in
  Music Signals*, 2005).
- Audio-reactive visual ideas were inspired by MilkDrop / projectM and Butterchurn.

## Tools

- Development was assisted by AI coding assistants (Anthropic's Claude and OpenAI's Codex).
  See `AI_DISCLOSURE.md` for scope, responsibilities, and limitations.
