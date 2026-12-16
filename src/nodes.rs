//! Node pipelines: a per-panel graph that maps a dataset's sample fields to displayed X, Y, Z
//! and colour. Evaluation is columnar (one vector per port), so statistics nodes see the whole
//! dataset. The original samples are never modified; the graph only defines a display mapping.
use crate::math::{Dataset, FIELDS};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Op {
    Field,
    Constant,
    Index,
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Min,
    Max,
    Mod,
    Atan2,
    Hypot,
    Neg,
    Abs,
    Sin,
    Cos,
    Tan,
    Tanh,
    Exp,
    Ln,
    SignedLog,
    Sqrt,
    Floor,
    Fract,
    Sign,
    Mix,
    Remap,
    Clamp,
    Smoothstep,
    Normalize,
    Rescale,
    Rank,
    CMul,
    CDiv,
    CPow,
    CExp,
    CLog,
    Rotate2,
    Rotate3,
    Scale3,
    Translate3,
    ToPolar,
    FromPolar,
    ToSpherical,
    FromSpherical,
    ProjectNd,
    Expression,
    Output,
    /// Clock: realtime seconds (panel ⏱ Realtime) or the timeline's time when rendering.
    Time,
    /// Pass-through knot for tidy wiring (double-click a wire to add one).
    Reroute,
    /// A named variable (its name is the node's text): typed value, or the value wired into
    /// "set". Read anywhere with a Get node or `$$name` in an Expression.
    Var,
    /// Reads the variable with this name (a pointer to a Var node, no re-wiring needed).
    Get,
    /// Loop: the start of a loop block ("name: a, b" declares the loop-carried values).
    /// Outputs the step k and the current values; the nodes between it and the Loop End of
    /// the same name are the body, run once per step.
    LoopStart,
    /// Loop: the end of a loop block. Inputs: continue (≤ 0.5 stops that sample before the
    /// step) and the next values. Outputs the final values and the steps done.
    LoopEnd,
    /// If block start ("name: a, b"): the region after it runs only when the condition holds.
    IfStart,
    /// If block end: the block's values when the condition held, else the incoming ones.
    IfEnd,
    /// a > b, a < b, a ≥ b, a ≤ b or a = b → 1 or 0.
    Compare,
    /// cond > 0.5 ? a : b.
    Select,
    /// and / or / not / xor of truth values (> 0.5).
    Logic,
    /// A 64-bit unsigned integer constant (typed as text).
    IntConst,
    /// 64-bit integer arithmetic (wrapping): add, sub, mul, xor, shl, shr, and, or, mod, eq, lt.
    IntOp,
    /// Integer → real (as f64).
    IntToFloat,
    /// Real → integer (truncating, saturating at 0 and 2⁶⁴−1).
    FloatToInt,
    /// Program memory: (re)create the named array with `size` cells (all 0).
    ArrayNew,
    /// Program memory: read cell i of the named array.
    ArrayGet,
    /// Program memory: write cell i of the named array.
    ArraySet,
    /// Program memory: number of cells of the named array.
    ArrayLen,
    /// Program output: one sample (the ten values and a status code).
    Emit,
    /// Program output: a triangle between three emitted samples (their indices).
    EmitFace,
    /// Seeded random stream (the generators the built-in sources use); draw number i per sample.
    Random,
    /// Complex power z^p with a per-sample real exponent (principal branch).
    CPowF,
    /// Domain: an n × n × n volume (x fastest, then y, then z).
    Volume,
    /// Generator sink: a surface mesh (marching tetrahedra) of a Volume's inside flags.
    Surface,
    /// Domain: an nx × ny grid of samples (rows y-major, as the native sources): x, y, i, j.
    Grid,
    /// Domain: a sequence of `count` samples: t from start to end, and the index k.
    Sequence,
    /// Riemann zeta ζ(s) (Euler–Maclaurin with the given number of terms).
    Zeta,
    /// Generator sink: builds the dataset (the ten sample values, a status, keep/stop rules)
    /// that the mapping then draws, for the Null source.
    Samples,
    /// The panel's built-in source (its name in the text), run natively: every sample value
    /// it computes, as outputs. Identical to the source by construction.
    Source,
    /// Escape-time iteration z ← f(z, c) (the node's text), per sample: the generator at the
    /// heart of Mandelbrot/Julia-style fractals. Uses the native formula engine; on a Null
    /// source its formula also drives the pixel-image renderer (deep zoom included).
    Iterate,
}
/// "name: a, b" → (name, [a, b]); a bare name has no values.
pub fn loop_decl(text: &str) -> (String, Vec<String>) {
    let (name, vars) = text.split_once(':').unwrap_or((text, ""));
    let vars = vars.split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).take(32).collect();
    (name.trim().to_ascii_lowercase(), vars)
}
thread_local! {
    /// Loop blocks being run on this thread: Loop Start id → (current values, step).
    static LOOP_CTX: std::cell::RefCell<HashMap<u32, (Vec<Vec<f64>>, f64)>> = std::cell::RefCell::new(HashMap::new());
    /// Random streams drawn so far: (kind, seed) → [(value, uniform)].
    static STREAMS: std::cell::RefCell<HashMap<(u8, u64), (u64, Vec<(f64, f64)>)>> = std::cell::RefCell::new(HashMap::new());
}
/// Draws 0..=max of stream (kind, seed), extending the cache as needed.
fn stream(kind: u8, seed: u64, max: usize, out: &mut Vec<(f64, f64)>) {
    STREAMS.with(|s| {
        let mut s = s.borrow_mut();
        let (state, vals) = s.entry((kind, seed)).or_insert((seed, vec![]));
        while vals.len() <= max {
            let v = match kind {
                0 => {
                    *state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                    let v = (*state >> 32) as u32;
                    (v as f64, v as f64 / u32::MAX as f64)
                }
                1 => {
                    *state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                    let v = (*state >> 33) as usize;
                    (v as f64, v as f64 / (1u64 << 31) as f64)
                }
                _ => {
                    *state ^= *state << 13;
                    *state ^= *state >> 7;
                    *state ^= *state << 17;
                    let v = *state >> 11;
                    (v as f64, v as f64 / (1u64 << 53) as f64)
                }
            };
            vals.push(v);
        }
        out.clear();
        out.extend_from_slice(&vals[..=max]);
    });
}
thread_local! {
    /// Time the Time node reports on this thread (set before evaluating a graph).
    static TIME: std::cell::Cell<f64> = const { std::cell::Cell::new(0.) };
}
pub fn set_time(t: f64) {
    TIME.with(|c| c.set(t));
}
pub fn time() -> f64 {
    TIME.with(|c| c.get())
}
pub struct Spec {
    pub title: &'static str,
    pub category: &'static str,
    pub inputs: &'static [&'static str],
    pub outputs: &'static [&'static str],
    /// Named numeric parameters and their defaults.
    pub params: &'static [(&'static str, f64)],
    pub help: &'static str,
}
macro_rules! spec {
    ($t:expr, $c:expr, [$($i:expr),*], [$($o:expr),*], [$(($p:expr, $d:expr)),*], $h:expr) => {
        Spec { title: $t, category: $c, inputs: &[$($i),*], outputs: &[$($o),*], params: &[$(($p, $d)),*], help: $h }
    };
}
impl Op {
    pub fn spec(self) -> Spec {
        use Op::*;
        match self {
            Field => spec!("Field", "Input", [], ["value"], [("field", 0.)], "One named field of every sample (input, output, magnitude, phase, iteration…)."),
            Constant => spec!("Constant", "Input", [], ["value"], [("value", 1.)], "The same number for every sample."),
            Index => spec!("Sample index", "Input", [], ["0…1", "index"], [], "Position of each sample in the dataset: normalised 0…1 and raw."),
            Add => spec!("Add", "Math", ["a", "b"], ["a+b"], [], "a + b"),
            Sub => spec!("Subtract", "Math", ["a", "b"], ["a−b"], [], "a − b"),
            Mul => spec!("Multiply", "Math", ["a", "b"], ["a·b"], [], "a × b"),
            Div => spec!("Divide", "Math", ["a", "b"], ["a/b"], [], "a ÷ b (division by zero gives a gap)"),
            Pow => spec!("Power", "Math", ["a", "b"], ["a^b"], [], "a raised to b"),
            Min => spec!("Minimum", "Math", ["a", "b"], ["min"], [], "Smaller of a and b"),
            Max => spec!("Maximum", "Math", ["a", "b"], ["max"], [], "Larger of a and b"),
            Mod => spec!("Modulo", "Math", ["a", "b"], ["a mod b"], [], "Euclidean remainder; wraps values into [0, b)"),
            Atan2 => spec!("Angle atan2", "Math", ["y", "x"], ["angle"], [], "Angle of the point (x, y) in radians"),
            Hypot => spec!("Length hypot", "Math", ["x", "y"], ["length"], [], "√(x² + y²)"),
            Neg => spec!("Negate", "Math", ["x"], ["−x"], [], "−x"),
            Abs => spec!("Absolute", "Math", ["x"], ["|x|"], [], "|x|"),
            Sin => spec!("Sine", "Math", ["x"], ["sin"], [], "sin x"),
            Cos => spec!("Cosine", "Math", ["x"], ["cos"], [], "cos x"),
            Tan => spec!("Tangent", "Math", ["x"], ["tan"], [], "tan x"),
            Tanh => spec!("Tanh", "Math", ["x"], ["tanh"], [], "Hyperbolic tangent: squashes any value into (−1, 1)"),
            Exp => spec!("Exponential", "Math", ["x"], ["eˣ"], [], "eˣ"),
            Ln => spec!("Natural log", "Math", ["x"], ["ln"], [], "ln x (non-positive values give gaps)"),
            SignedLog => spec!("Signed log", "Math", ["x"], ["slog"], [], "sign(x)·ln(1+|x|): compresses large values, keeps sign"),
            Sqrt => spec!("Square root", "Math", ["x"], ["√"], [], "√x"),
            Floor => spec!("Floor", "Math", ["x"], ["⌊x⌋"], [], "Round down: creates terraces"),
            Fract => spec!("Fraction", "Math", ["x"], ["frac"], [], "x − ⌊x⌋: repeating sawtooth"),
            Sign => spec!("Sign", "Math", ["x"], ["sign"], [], "−1, 0 or 1"),
            Mix => spec!("Mix", "Shape", ["a", "b", "t"], ["mix"], [], "a·(1−t) + b·t: blend two mappings (animate t on the timeline)"),
            Remap => spec!("Remap", "Shape", ["x"], ["y"], [("from low", 0.), ("from high", 1.), ("to low", 0.), ("to high", 1.)], "Linear map of one range onto another"),
            Clamp => spec!("Clamp", "Shape", ["x"], ["y"], [("low", 0.), ("high", 1.)], "Limit to a range"),
            Smoothstep => spec!("Smoothstep", "Shape", ["x"], ["y"], [("edge 0", 0.), ("edge 1", 1.)], "Smooth 0→1 transition between two edges"),
            Normalize => spec!("Standardise", "Statistics", ["x"], ["z-score"], [], "(x − mean) / standard deviation over the dataset"),
            Rescale => spec!("Rescale 0…1", "Statistics", ["x"], ["0…1"], [], "Min–max scaling over the dataset"),
            Rank => spec!("Rank", "Statistics", ["x"], ["percentile"], [], "Percentile of each value in the dataset (0…1): equalises skewed fields"),
            CMul => spec!("Complex multiply", "Complex", ["a re", "a im", "b re", "b im"], ["re", "im"], [], "(a)(b) for complex numbers"),
            CDiv => spec!("Complex divide", "Complex", ["a re", "a im", "b re", "b im"], ["re", "im"], [], "a / b for complex numbers"),
            CPow => spec!("Complex power", "Complex", ["re", "im"], ["re", "im"], [("power", 2.)], "zⁿ (principal branch)"),
            CExp => spec!("Complex exp", "Complex", ["re", "im"], ["re", "im"], [], "eᶻ"),
            CLog => spec!("Complex log", "Complex", ["re", "im"], ["re", "im"], [], "ln z (principal branch; the angle wraps at ±π)"),
            Rotate2 => spec!("Rotate plane", "Transform", ["a", "b", "+angle"], ["a'", "b'"], [("angle", 0.)], "Rotate any two coordinates by an angle (radians); the +angle input adds to it (wire a Time node in to spin it). Use it on a pair of higher dimensions to bring hidden structure into view."),
            Rotate3 => spec!("Rotate 3D", "Transform", ["x", "y", "z", "+yaw", "+pitch", "+roll"], ["x", "y", "z"], [("yaw", 0.), ("pitch", 0.), ("roll", 0.)], "Rotate a point in 3-D (radians). The +yaw/+pitch/+roll inputs add to the angles: wire Time × speed into +yaw to turn the structure."),
            Scale3 => spec!("Scale 3D", "Transform", ["x", "y", "z", "+x", "+y", "+z"], ["x", "y", "z"], [("x", 1.), ("y", 1.), ("z", 1.)], "Scale each axis; the + inputs add to the factors (e.g. a pulsing sine)"),
            Translate3 => spec!("Translate 3D", "Transform", ["x", "y", "z", "+x", "+y", "+z"], ["x", "y", "z"], [("x", 0.), ("y", 0.), ("z", 0.)], "Shift each axis; the + inputs add to the shifts"),
            ToPolar => spec!("To polar", "Transform", ["x", "y"], ["r", "θ"], [], "Cartesian → polar (θ wraps at ±π)"),
            FromPolar => spec!("From polar", "Transform", ["r", "θ"], ["x", "y"], [], "Polar → Cartesian"),
            ToSpherical => spec!("To spherical", "Transform", ["x", "y", "z"], ["r", "θ", "φ"], [], "Cartesian → spherical (r, polar angle, azimuth)"),
            FromSpherical => spec!("From spherical", "Transform", ["r", "θ", "φ"], ["x", "y", "z"], [], "Spherical → Cartesian"),
            ProjectNd => spec!("Project N-D → 3D", "Dimension", ["x", "y", "z", "w1", "w2", "w3"], ["x", "y", "z"], [("mode", 0.), ("strength", 0.6), ("distance", 4.)], "Bring up to three extra dimensions into XYZ. mode 0: weighted (XYZ + strength·Σwᵢ·dirᵢ). mode 1: perspective divide by (distance − wᵢ). Unconnected extras contribute nothing. Lossy: different points can land together."),
            Expression => spec!("Expression", "Custom", ["a", "b", "c", "d"], ["value"], [], "Type any formula. Variables: a b c d (inputs), $$name (a graph Variable), $anything (each $name you type adds an input pin, e.g. $speed, $pizza), re im (input), ore oim (output), mag phase n param diag pz (fields), i (index 0…1), time (seconds: realtime clock or timeline), pi, e. Logic: gt lt ge le eq (1 or 0), select(cond, a, b), finite(x). powi(x, n) = integer power. Functions: sin cos tan asin acos atan atan2 sinh cosh tanh exp ln log10 sqrt abs floor ceil fract sign min max pow hypot mod clamp mix."),
            Time => spec!("Time", "Input", [], ["seconds", "loop 0…1", "sin", "cos"], [("speed", 1.), ("period", 4.)], "Time in seconds × speed: the panel's realtime clock while ⏱ Realtime is on, otherwise the timeline's time (frame ÷ fps), so renders animate exactly. loop = fraction of the period; sin/cos go round once per period. Like Unreal's Time node."),
            Reroute => spec!("Reroute", "Utility", ["in"], ["out"], [], "Passes its input through unchanged: a knot to keep wiring tidy. Double-click a wire to add one."),
            Var => spec!("Variable", "Variables", ["set"], ["value"], [("value", 0.)], "A named value for the whole graph: the typed value, or whatever is wired into set. Read it anywhere with a Get node of the same name or $$name inside an Expression. Double-click the header to rename (Gets and $$ references follow)."),
            IfStart => spec!("If start", "Loop", ["condition"], [], [], "Starts an If block. Type a declaration like  check: x, y  (the values that pass through). Nodes that use this block's values run only when condition > 0.5; the If End of the same name outputs their results, or the incoming values when the condition was false."),
            IfEnd => spec!("If end", "Loop", [], [], [], "Ends the If block of the same name: wire the block's results in (unwired = the incoming value)."),
            Compare => spec!("Compare", "Logic", ["a", "b"], ["result"], [("op", 0.)], "op 0: a > b, 1: a < b, 2: a ≥ b, 3: a ≤ b, 4: a = b. Gives 1 or 0."),
            Select => spec!("Select", "Logic", ["condition", "if true", "if false"], ["value"], [], "condition > 0.5 ? if true : if false (both are computed; use an If block to skip work or side effects)."),
            Logic => spec!("Logic", "Logic", ["a", "b"], ["result"], [("op", 0.)], "op 0: a and b, 1: or, 2: not a, 3: xor (truth = value > 0.5). Gives 1 or 0."),
            IntConst => spec!("Integer", "Integer", [], ["value"], [], "A whole number 0 … 2⁶⁴−1, typed as text (exact)."),
            IntOp => spec!("Integer op", "Integer", ["a", "b"], ["value"], [("op", 0.)], "64-bit integers, wrapping: op 0 add, 1 sub, 2 mul, 3 xor, 4 shift left, 5 shift right, 6 and, 7 or, 8 mod, 9 equal (→ 1.0/0.0), 10 less (→ 1.0/0.0). Random generators are built from these (multiply-add, xor-shift)."),
            IntToFloat => spec!("Integer → real", "Integer", ["integer"], ["value"], [], "The integer as a real number (rounded to the nearest f64)."),
            FloatToInt => spec!("Real → integer", "Integer", ["value"], ["integer"], [], "Truncates toward zero (negative → 0, too large → 2⁶⁴−1)."),
            ArrayNew => spec!("Array new", "Memory", ["size", "after"], ["done"], [], "Creates (or clears) the named array with size cells, all 0. Name it in the text box. Wire 'after' to order it after other steps."),
            ArrayGet => spec!("Array get", "Memory", ["index", "after"], ["value"], [], "Reads cell index of the named array (NaN outside it). Wire 'after' to a write that must happen first."),
            ArraySet => spec!("Array set", "Memory", ["index", "value", "after"], ["done"], [], "Writes value into cell index of the named array. 'after' orders it; 'done' lets later steps wait for it."),
            ArrayLen => spec!("Array length", "Memory", ["after"], ["cells"], [], "Number of cells of the named array."),
            Emit => Spec { title: "Emit sample", category: "Program", inputs: &["input.re", "input.im", "output.re", "output.im", "magnitude", "phase", "iteration", "parameter", "diagnostic", "pz", "status", "after"], outputs: &["done"], params: &[("escape-time display", 0.)], help: "Adds one sample to the Null source's data each time it runs (inside loops: once per step; inside an If: only when the condition holds). Status code: 0 unresolved, 1 escaped, 2 exploratory, 3 unstable, 4 pole/nonfinite, 5 finite sample, 6 grid sample, 7 retained, 8 bounded, 9 sampled surface, 10 periodic attractor, 11 chaotic orbit sample, 12 period unresolved, 13 real bifurcation slice. Escape-time display 1: dark interior and seams as for Mandelbrot and Julia." },
            EmitFace => spec!("Emit triangle", "Program", ["a", "b", "c", "after"], ["done"], [], "Adds a triangle between samples a, b and c (their emit order, from 0) to the surface."),
            LoopStart => spec!("Loop start", "Loop", ["count"], ["k"], [], "Starts a loop block. Type a declaration like  chaos: x, y  — the loop's name and its loop-carried values (pins appear for each). count = steps per sample (per-sample counts work). Wire the values through any nodes into the Loop End of the same name: that is the body, run once per step. Values from outside the loop can be used inside unchanged."),
            LoopEnd => spec!("Loop end", "Loop", ["continue"], ["k"], [], "Ends the loop block with the same declaration as its Loop Start. Wire the next values in (unwired = unchanged) and optionally continue (≤ 0.5 stops that sample before this step, like a while loop). Outputs the final values and k = steps done."),
            Random => spec!("Random stream", "Generator", ["draw"], ["value", "uniform"], [("kind", 0.), ("seed", 7.)], "Draw number i of a seeded random stream (exact, any order): kind 0 = 64-bit LCG, value = high 32 bits, uniform = value / (2³²−1) (Sierpinski family); kind 1 = LCG, value = top 31 bits (Koch); kind 2 = xorshift64, value = top 53 bits, uniform = value / 2⁵³ (hypercube sampling)."),
            CPowF => spec!("Complex power (real exponent)", "Complex", ["re", "im", "p"], ["re", "im"], [], "z^p for a per-sample real exponent p (principal branch)."),
            Volume => spec!("Volume", "Domain", [], ["x", "y", "z"], [("n", 48.), ("centre x", 0.), ("centre y", 0.), ("centre z", 0.), ("half-extent", 1.2)], "The samples of a Null source as an n³ volume around the centre (x fastest, then y, then z). One domain node per generator."),
            Surface => Spec { title: "Surface", category: "Generator", inputs: &["inside", "iteration", "parameter", "diagnostic"], outputs: &[], params: &[], help: "Builds a surface mesh (marching tetrahedra) where the Volume's inside flag (> 0.5) changes: one sample per vertex (x, y, z at edge midpoints; magnitude and phase from them; iteration, parameter and diagnostic from the inputs) and the triangles between them. Use instead of Samples, with a Volume domain." },
            Grid => spec!("Grid", "Domain", [], ["x", "y", "i", "j"], [("nx", 160.), ("ny", 160.), ("x min", -2.), ("x max", 1.), ("y min", -1.5), ("y max", 1.5)], "The samples of a Null source as an nx × ny grid (rows run along x, then y, as in the built-in sources): coordinates x, y and integer indices i, j. One domain node per generator."),
            Sequence => spec!("Sequence", "Domain", [], ["t", "k"], [("count", 1000.), ("start", 0.), ("end", 1.)], "The samples of a Null source as a sequence: t runs evenly from start to end, k = 0, 1, 2 … One domain node per generator."),
            Zeta => spec!("Zeta ζ(s)", "Complex", ["s re", "s im"], ["re", "im"], [("terms", 64.)], "Riemann zeta function by Euler–Maclaurin summation with this many terms (the pole at s = 1 gives NaN)."),
            Samples => Spec { title: "Samples", category: "Generator", inputs: &["input.re", "input.im", "output.re", "output.im", "magnitude", "phase", "iteration", "parameter", "diagnostic", "pz", "status", "keep", "stop after", "stop before"], outputs: &[], params: &[("escape-time display", 0.), ("max rows", 0.)], help: "Turns the generator into samples, one per domain row: the ten sample values the mapping and colours use, a status code (0 unresolved, 1 escaped, 2 exploratory, 3 unstable, 4 pole/nonfinite, 5 finite sample, 6 grid sample, 7 retained, 8 bounded), keep (rows ≤ 0.5 are dropped), stop after / stop before (> 0.5 ends the list after / before this row, for orbits). Escape-time display 1: interior colouring and seams as for Mandelbrot and Julia. Max rows > 0 stops once that many samples are kept (rejection sampling)." },
            Source => spec!("Source", "Generator", [], ["input.re", "input.im", "output.re", "output.im", "magnitude", "phase", "iteration", "parameter", "diagnostic", "pz"], [], "The panel's source, computed by its native generator (settings in the sidebar → Source): every value of every sample. Wire any of them onward. Mandelbrot and Julia can also be opened as Iterate nodes (Source → Open as nodes) for full control."),
            Iterate => spec!("Iterate", "Generator", ["c re", "c im", "z₀ re", "z₀ im", "count"], ["n", "z re", "z im", "|z|", "inside", "count", "arg z"], [("iterations", 200.), ("escape radius", 4.)], "Iterates z ← f(z, c) from z₀ until |z| passes the escape radius (type the formula: z^2 + c, z^3 + c, abs(z)^2 + c, sin(z)*c …; ';' alternates formulas per step). n = smooth escape count (iterations when it never escapes), the final z, |z|, inside = 1 unless |z|² ended above the escape radius², count = whole iterations done, arg z = angle of the final z. Wire count to iterate a different number of times per sample (orbits: k); unwired it uses the iterations setting. Mandelbrot: wire the sample into c. Julia: wire it into z₀ and type c. On a Null source, Pixel image mode renders this formula with the full deep-zoom engine."),
            Get => spec!("Get variable", "Variables", [], ["value"], [], "Reads the variable of this name (double-click the header to choose the name). Use as many as you like instead of long wires."),
            Output => Spec { title: "Output", category: "Output", inputs: &["X", "Y", "Z", "Colour"], outputs: &[], params: &[("palette", 0.), ("auto range", 1.)], help: "What is displayed. Unconnected X/Y/Z are 0. Colour: connect any value; with auto range 1 it is scaled to the dataset's min…max, then mapped through the palette (0 hue wheel, 1 heat, 2 ice, 3 grayscale, 4 twilight). Unconnected colour uses the panel's colour field." },
        }
    }
    pub const ALL: [Op; 80] = {
        use Op::*;
        [
            Field, Constant, Index, Add, Sub, Mul, Div, Pow, Min, Max, Mod, Atan2, Hypot, Neg, Abs, Sin, Cos, Tan, Tanh, Exp, Ln, SignedLog, Sqrt, Floor, Fract, Sign, Mix, Remap, Clamp, Smoothstep, Normalize, Rescale, Rank, CMul, CDiv, CPow, CExp, CLog, Rotate2, Rotate3, Scale3, Translate3, ToPolar, FromPolar, ToSpherical, FromSpherical, ProjectNd, Expression, Output, Time, Reroute, Var, Get, Iterate, Source, Grid, Sequence, Zeta, Samples, LoopStart, LoopEnd, Random, CPowF, Volume, Surface, IfStart, IfEnd, Compare, Select, Logic, IntConst, IntOp, IntToFloat, FloatToInt, ArrayNew, ArrayGet, ArraySet, ArrayLen, Emit, EmitFace,
        ]
    };
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: u32,
    pub op: Op,
    pub pos: [f32; 2],
    #[serde(default)]
    pub params: Vec<f64>,
    /// Value used by each input when nothing is connected.
    #[serde(default)]
    pub defaults: Vec<f64>,
    #[serde(default)]
    pub text: String,
    /// Extra width and height the user gave the node (canvas units; 0 = default size).
    #[serde(default)]
    pub size: [f32; 2],
}
impl Node {
    /// Input pins: the op's, plus one per `$name` in an Expression's formula.
    pub fn input_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.op.spec().inputs.iter().map(|s| s.to_string()).collect();
        if self.op == Op::Expression {
            v.extend(expr::dollar_vars(&self.text).into_iter().map(|n| format!("${n}")));
        }
        if matches!(self.op, Op::LoopStart | Op::LoopEnd | Op::IfStart | Op::IfEnd) {
            v.extend(self.loop_decl().1);
        }
        v
    }
    /// Loop declaration "name: a, b" → (name, values).
    pub fn loop_decl(&self) -> (String, Vec<String>) {
        loop_decl(&self.text)
    }
    /// Output pins: the op's, plus one per `set $name = …` in an Expression. (`set $$name`
    /// defines a graph variable instead: read with Get or `$$name`, no pin.)
    pub fn output_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.op.spec().outputs.iter().map(|s| s.to_string()).collect();
        if self.op == Op::Expression {
            v.extend(expr::assigned(&self.text).0.into_iter().map(|n| format!("${n}")));
        }
        if self.op == Op::LoopStart {
            v.extend(self.loop_decl().1);
        }
        if matches!(self.op, Op::IfStart | Op::IfEnd) {
            return self.loop_decl().1;
        }
        if self.op == Op::LoopEnd {
            let mut vars = self.loop_decl().1;
            vars.push("k".into());
            return vars;
        }
        v
    }
    pub fn output_count(&self) -> usize {
        self.output_names().len()
    }
    pub fn input_count(&self) -> usize {
        self.op.spec().inputs.len()
            + match self.op {
                Op::Expression => expr::dollar_vars(&self.text).len(),
                Op::LoopStart | Op::LoopEnd | Op::IfStart | Op::IfEnd => self.loop_decl().1.len(),
                _ => 0,
            }
    }
    pub fn new(id: u32, op: Op, pos: [f32; 2]) -> Self {
        let s = op.spec();
        let defaults = s.inputs.iter().map(|n| if matches!(*n, "b" | "b re") && matches!(op, Op::Mul | Op::Div | Op::Pow) { 1. } else { 0. }).collect();
        Self { id, op, pos, params: s.params.iter().map(|p| p.1).collect(), defaults, text: match op { Op::Expression => "a".into(), Op::Var | Op::Get => "myvar".into(), Op::Iterate => "z^2 + c".into(), Op::LoopStart | Op::LoopEnd => "loop: x".into(), Op::IfStart | Op::IfEnd => "check: x".into(), Op::IntConst => "0".into(), Op::ArrayNew | Op::ArrayGet | Op::ArraySet | Op::ArrayLen => "data".into(), _ => String::new() }, size: [0.; 2] }
    }
    pub fn param(&self, k: usize) -> f64 {
        self.params.get(k).copied().unwrap_or_else(|| self.op.spec().params.get(k).map_or(0., |p| p.1))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// (node id, output port)
    pub from: (u32, usize),
    /// (node id, input port)
    pub to: (u32, usize),
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Graph {
    pub enabled: bool,
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
    /// Weights used by "Project N-D → 3D" nodes: one direction per extra dimension.
    pub nd_weights: Vec<[f64; 3]>,
    /// Comment boxes: labelled, coloured areas that group the nodes inside them.
    pub comments: Vec<Comment>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Comment {
    pub id: u32,
    /// Canvas position and size: x, y, width, height.
    pub rect: [f32; 4],
    pub title: String,
    pub desc: String,
    pub color: [u8; 3],
}
impl Default for Comment {
    fn default() -> Self {
        Self { id: 0, rect: [0., 0., 420., 260.], title: "Comment".into(), desc: String::new(), color: [70, 110, 170] }
    }
}
pub struct Outputs {
    pub xyz: Vec<[f64; 3]>,
    pub color: Option<Vec<f64>>,
}
/// Evaluation results per node and output (for previews in the editor).
pub type Columns = HashMap<u32, Vec<Vec<f64>>>;

impl Graph {
    pub fn next_comment_id(&self) -> u32 {
        self.comments.iter().map(|c| c.id).max().map_or(1, |m| m + 1)
    }
    pub fn next_id(&self) -> u32 {
        self.nodes.iter().map(|n| n.id + 1).max().unwrap_or(1)
    }
    pub fn node(&self, id: u32) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }
    /// Spread every node (and comment) out by `k`: more room between nodes.
    pub fn spread(mut self, k: f32) -> Self {
        for n in &mut self.nodes {
            n.pos = [n.pos[0] * k, n.pos[1] * k];
        }
        for c in &mut self.comments {
            c.rect = [c.rect[0] * k, c.rect[1] * k, c.rect[2], c.rect[3]];
        }
        self
    }
    pub fn add(&mut self, op: Op, pos: [f32; 2]) -> u32 {
        let id = self.next_id();
        self.nodes.push(Node::new(id, op, pos));
        id
    }
    pub fn remove(&mut self, id: u32) {
        if self.node(id).is_some_and(|n| n.op == Op::Output) {
            return;
        }
        self.nodes.retain(|n| n.id != id);
        self.links.retain(|l| l.from.0 != id && l.to.0 != id);
    }
    /// Would linking `from` → `to` create a cycle?
    pub fn creates_cycle(&self, from: u32, to: u32) -> bool {
        if from == to {
            return true;
        }
        // Is `from` reachable downstream of `to`?
        let mut stack = vec![to];
        let mut seen = std::collections::HashSet::new();
        while let Some(n) = stack.pop() {
            if n == from {
                return true;
            }
            if seen.insert(n) {
                stack.extend(self.links.iter().filter(|l| l.from.0 == n).map(|l| l.to.0));
            }
        }
        false
    }
    /// Connect, replacing whatever fed that input. Refuses cycles and invalid ports.
    pub fn connect(&mut self, from: (u32, usize), to: (u32, usize)) -> Result<(), String> {
        let (Some(a), Some(b)) = (self.node(from.0), self.node(to.0)) else { return Err("Unknown node".into()) };
        if from.1 >= a.output_count() || to.1 >= b.input_count() {
            return Err("No such port".into());
        }
        if self.creates_cycle(from.0, to.0) {
            return Err("That link would create a loop".into());
        }
        self.links.retain(|l| l.to != to);
        self.links.push(Link { from, to });
        Ok(())
    }
    /// The Variable node with this name (case-insensitive).
    pub fn var(&self, name: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.op == Op::Var && n.text.eq_ignore_ascii_case(name))
    }
    /// Where a variable's value comes from: (node, output port) of its Var node or of the
    /// Expression that defines it with `set $$name = …`.
    pub fn var_source(&self, name: &str) -> Option<(u32, usize)> {
        let name = name.to_ascii_lowercase();
        if let Some(v) = self.var(&name) {
            return Some((v.id, 0));
        }
        self.nodes.iter().find_map(|n| (n.op == Op::Expression).then(|| expr::defined_globals(&n.text).iter().position(|g| *g == name).map(|k| (n.id, n.output_count() + k))).flatten())
    }
    /// Every variable name in the graph (Var nodes and Expression definitions).
    pub fn var_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.nodes.iter().filter(|n| n.op == Op::Var).map(|n| n.text.to_ascii_lowercase()).collect();
        for n in self.nodes.iter().filter(|n| n.op == Op::Expression) {
            v.extend(expr::defined_globals(&n.text));
        }
        v
    }
    /// Rename a variable and every Get / $$ reference to it.
    pub fn rename_var(&mut self, old: &str, new: &str) {
        for n in &mut self.nodes {
            match n.op {
                Op::Var | Op::Get if n.text.eq_ignore_ascii_case(old) => n.text = new.to_string(),
                Op::Expression => n.text = expr::rename_global(&n.text, old, new),
                _ => {}
            }
        }
    }
    pub fn output(&self) -> Option<&Node> {
        self.nodes.iter().find(|n| n.op == Op::Output)
    }
    /// The graph equivalent of the classic field mapping + transform stack, so switching to
    /// nodes never changes what is shown.
    pub fn from_transform(t: &crate::math::Transform) -> Self {
        let mut g = Graph { enabled: true, ..Default::default() };
        // Generous spacing so wires and labels stay readable.
        let col = |g: &mut Graph, op: Op, x: f32, y: f32| g.add(op, [x * 1.45, y * 1.45]);
        let fields: Vec<u32> = (0..3)
            .map(|k| {
                let id = col(&mut g, Op::Field, 0., k as f32 * 90.);
                g.nodes.last_mut().unwrap().params = vec![t.axes[k] as f64];
                id
            })
            .collect();
        let mut cur: Vec<(u32, usize)> = fields.iter().map(|id| (*id, 0)).collect();
        let mut x = 190.;
        if t.polar {
            let p = col(&mut g, Op::ToPolar, x, 0.);
            g.connect(cur[0], (p, 0)).unwrap();
            g.connect(cur[1], (p, 1)).unwrap();
            cur[0] = (p, 0);
            cur[1] = (p, 1);
            x += 170.;
        }
        if t.log {
            for k in 0..3 {
                let n = col(&mut g, Op::SignedLog, x, k as f32 * 90.);
                g.connect(cur[k], (n, 0)).unwrap();
                cur[k] = (n, 0);
            }
            x += 170.;
        }
        if t.normalize {
            for k in 0..3 {
                let n = col(&mut g, Op::Normalize, x, k as f32 * 90.);
                g.connect(cur[k], (n, 0)).unwrap();
                cur[k] = (n, 0);
            }
            x += 170.;
        }
        if t.scale != [1.; 3] {
            let s = col(&mut g, Op::Scale3, x, 0.);
            g.nodes.last_mut().unwrap().params = t.scale.to_vec();
            for k in 0..3 {
                g.connect(cur[k], (s, k)).unwrap();
                cur[k] = (s, k);
            }
            x += 170.;
        }
        if t.rotation != 0. {
            let r = col(&mut g, Op::Rotate2, x, 0.);
            g.nodes.last_mut().unwrap().params = vec![t.rotation];
            g.connect(cur[0], (r, 0)).unwrap();
            g.connect(cur[1], (r, 1)).unwrap();
            cur[0] = (r, 0);
            cur[1] = (r, 1);
            x += 170.;
        }
        if t.shift != [0.; 3] {
            let s = col(&mut g, Op::Translate3, x, 0.);
            g.nodes.last_mut().unwrap().params = t.shift.to_vec();
            for k in 0..3 {
                g.connect(cur[k], (s, k)).unwrap();
                cur[k] = (s, k);
            }
            x += 170.;
        }
        let out = col(&mut g, Op::Output, x, 60.);
        for k in 0..3 {
            g.connect(cur[k], (out, k)).unwrap();
        }
        let c = col(&mut g, Op::Field, x - 170., 300.);
        g.nodes.last_mut().unwrap().params = vec![t.color as f64];
        let _ = c;
        g
    }
    /// Replace every Field node with the matching output of `outputs[field]` (node, port), or
    /// drop it when it feeds nothing. Used to put a generator in front of a mapping.
    pub fn rewire_fields(&mut self, keep: &[u32], outputs: &dyn Fn(usize) -> (u32, usize)) {
        let fields: Vec<(u32, usize)> = self.nodes.iter().filter(|n| n.op == Op::Field && !keep.contains(&n.id)).map(|n| (n.id, n.param(0) as usize)).collect();
        for (id, f) in fields {
            let to = outputs(f);
            for l in self.links.iter_mut().filter(|l| l.from.0 == id) {
                l.from = to;
            }
            self.nodes.retain(|n| n.id != id);
        }
    }
    /// The node graph for a view: its source as a native Source node (in a labelled comment
    /// box), then the same mapping as the inspector's. Null sources keep Field nodes (the grid).
    pub fn for_view(t: &crate::math::Transform, source: crate::math::Source) -> Self {
        let mut g = Self::from_transform(t);
        if source == crate::math::Source::Null {
            return g;
        }
        for n in &mut g.nodes {
            n.pos[0] += 260.;
        }
        let src = g.add(Op::Source, [30., 60.]);
        g.nodes.last_mut().unwrap().text = crate::presets::source_name(source).into();
        g.rewire_fields(&[], &|f| (src, f));
        g.comments.push(Comment { id: g.next_comment_id(), rect: [0., 0., 270., 330.], title: format!("{} (native generator)", crate::presets::source_name(source)), desc: "Settings: sidebar → Source.".into(), color: [70, 110, 170] });
        g
    }
    pub fn validate(&self) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        if self.nodes.len() > 5000 || self.links.len() > 20000 {
            return Err("Node graphs are limited to 5 000 nodes".into());
        }
        if self.nodes.iter().filter(|n| n.op == Op::Output).count() != 1 {
            return Err("A node graph needs exactly one Output node".into());
        }
        for n in &self.nodes {
            if n.params.iter().chain(&n.defaults).any(|x| !x.is_finite()) {
                return Err(format!("Node {} has a non-finite parameter", n.id));
            }
            if n.op == Op::Field && !(0..FIELDS.len()).contains(&(n.param(0) as usize)) {
                return Err("Field node refers to an unknown field".into());
            }
            if n.op == Op::Expression {
                expr::parse_program(&n.text).map_err(|e| format!("Expression “{}”: {e}", n.text))?;
                for g in expr::global_vars(&n.text) {
                    if self.var_source(&g).is_none() {
                        return Err(format!("Expression uses $${g} but there is no Variable named {g}"));
                    }
                }
            }
            if n.op == Op::Iterate {
                crate::formula::Program::parse(&n.text).map_err(|e| format!("Iterate “{}”: {e}", n.text))?;
                if !(1. ..=1e6).contains(&n.param(0)) {
                    return Err("Iterate: iterations must be 1…1 000 000".into());
                }
            }
            if matches!(n.op, Op::Var | Op::Get) && !expr::valid_name(&n.text) {
                return Err(format!("“{}” is not a valid variable name (letters, digits, _)", n.text));
            }
            if n.op == Op::Get && self.var_source(&n.text).is_none() {
                return Err(format!("Get “{}”: there is no Variable with that name", n.text));
            }
        }
        let names = self.var_names();
        for (k, a) in names.iter().enumerate() {
            if names[..k].contains(a) {
                return Err(format!("Two variables are named “{a}” (Var nodes and set $$… must be unique)"));
            }
        }
        Ok(())
    }
    /// Evaluate every node for the whole dataset.
    /// Status names the Samples node's code selects (the native sources' statuses).
    pub const STATUS: [&'static str; 14] = ["unresolved", "escaped", "exploratory", "unstable", "pole/nonfinite", "finite sample", "grid sample", "retained", "bounded", "sampled surface", "periodic attractor", "chaotic orbit sample", "period unresolved", "real bifurcation slice"];
    /// The generator part of the graph: the Samples node and everything it depends on
    /// (comments dropped), so editing the mapping does not regenerate the samples.
    pub fn generator_part(&self) -> Option<Graph> {
        if crate::program::is_program(self) {
            return Some(crate::program::program_part(self));
        }
        let s = self.nodes.iter().find(|n| matches!(n.op, Op::Samples | Op::Surface))?.id;
        let mut keep = vec![s];
        let mut k = 0;
        while k < keep.len() {
            let id = keep[k];
            for l in self.links.iter().filter(|l| l.to.0 == id) {
                if !keep.contains(&l.from.0) {
                    keep.push(l.from.0);
                }
            }
            // Variables read by name are dependencies too.
            if let Some(n) = self.node(id) {
                let names: Vec<String> = match n.op {
                    Op::Get => vec![n.text.clone()],
                    Op::Expression => expr::global_vars(&n.text),
                    _ => vec![],
                };
                for name in names {
                    if let Some((src, _)) = self.var_source(&name) {
                        if !keep.contains(&src) {
                            keep.push(src);
                        }
                    }
                }
            }
            k += 1;
        }
        let mut g = Graph { enabled: true, nd_weights: self.nd_weights.clone(), ..Default::default() };
        // Positions are irrelevant to the result: zero them so moving nodes does not regenerate.
        g.nodes = self.nodes.iter().filter(|n| keep.contains(&n.id)).cloned().map(|mut n| { n.pos = [0.; 2]; n.size = [0.; 2]; n }).collect();
        g.links = self.links.iter().filter(|l| keep.contains(&l.from.0) && keep.contains(&l.to.0)).copied().collect();
        Some(g)
    }
    /// Run a generator graph (its Samples node) into a dataset.
    pub fn generate_dataset_with(&self, runner: crate::program::Runner) -> Result<crate::math::Dataset, String> {
        if crate::program::is_program(self) {
            let start = std::time::Instant::now();
            let p = crate::program::cached(self)?;
            let fir_ms = start.elapsed().as_secs_f64() * 1000.;
            let mut d = p.run_with(runner)?;
            if let Some(t) = &mut d.run_timing { t.fir_ms = fir_ms; }
            return Ok(d);
        }
        let s = self.nodes.iter().find(|n| matches!(n.op, Op::Samples | Op::Surface)).ok_or("The generator has no Samples or Surface node")?;
        let domains: Vec<&Node> = self.nodes.iter().filter(|n| matches!(n.op, Op::Grid | Op::Sequence | Op::Volume)).collect();
        let rows = match domains.as_slice() {
            [d] if d.op == Op::Grid => d.param(0).max(1.) as usize * d.param(1).max(1.) as usize,
            [d] if d.op == Op::Volume => (d.param(0).max(2.) as usize).pow(3),
            [d] => d.param(0).max(1.) as usize,
            [] => return Err("The generator needs a domain node (Grid, Sequence or Volume)".into()),
            _ => return Err("Use one domain node (Grid, Sequence or Volume) per generator".into()),
        };
        if rows > 4_000_000 {
            return Err(format!("{rows} samples is too many (at most 4 000 000)"));
        }
        let blank = crate::math::Dataset { rows: vec![crate::math::Sample { fields: [0.; 10], status: "grid sample" }; rows], ..Default::default() };
        let mut memo: Columns = HashMap::new();
        let mut visiting = vec![];
        let col = |port: usize, memo: &mut Columns, visiting: &mut Vec<u32>| -> Result<Option<Vec<f64>>, String> {
            match self.links.iter().find(|l| l.to == (s.id, port)) {
                Some(l) => {
                    self.eval_node(l.from.0, &blank, memo, visiting)?;
                    Ok(memo.get(&l.from.0).and_then(|o| o.get(l.from.1)).cloned())
                }
                None => Ok(None),
            }
        };
        if s.op == Op::Surface {
            let dom = domains[0];
            if dom.op != Op::Volume {
                return Err("Surface needs a Volume domain".into());
            }
            let m = dom.param(0).max(2.) as usize;
            let mut get = |port: usize| -> Result<Vec<f64>, String> { Ok(col(port, &mut memo, &mut visiting)?.unwrap_or_else(|| vec![0.; rows])) };
            let inside: Vec<bool> = get(0)?.iter().map(|v| *v > 0.5).collect();
            let (iteration, parameter, diagnostic) = (get(1)?[0], get(2)?[0], get(3)?[0]);
            let pos = self.eval_columns(dom.id, &blank, &mut memo, &mut visiting)?;
            let (points, faces) = crate::bulb::surface(m, &inside, |id| [pos[0][id], pos[1][id], pos[2][id]]);
            let rows = points
                .into_iter()
                .map(|p| crate::math::Sample { fields: [p[0], p[1], 0., 0., crate::bulb::dot(p, p).sqrt(), p[1].atan2(p[0]), iteration, parameter, diagnostic, p[2]], status: "sampled surface" })
                .collect();
            return Ok(crate::math::Dataset { rows, faces, warning: String::new(), ..Default::default() });
        }
        let max_rows = s.param(1).max(0.) as usize;
        let mut cols: Vec<Vec<f64>> = Vec::with_capacity(14);
        for port in 0..14 {
            let default = match port {
                10 => 6.,
                11 => 1.,
                _ => 0.,
            };
            cols.push(col(port, &mut memo, &mut visiting)?.unwrap_or_else(|| vec![default; rows]));
        }
        let mut d = crate::math::Dataset::default();
        for k in 0..rows {
            if cols[13][k] > 0.5 {
                break;
            }
            if cols[11][k] > 0.5 {
                let status = Self::STATUS.get(cols[10][k].round().max(0.) as usize).copied().unwrap_or("exploratory");
                d.rows.push(crate::math::Sample { fields: std::array::from_fn(|f| cols[f][k]), status });
                if max_rows > 0 && d.rows.len() >= max_rows {
                    break;
                }
            }
            if cols[12][k] > 0.5 {
                break;
            }
        }
        Ok(d)
    }
    /// Evaluate one node's output columns.
    fn eval_columns(&self, id: u32, d: &Dataset, memo: &mut Columns, visiting: &mut Vec<u32>) -> Result<Vec<Vec<f64>>, String> {
        self.eval_node(id, d, memo, visiting)?;
        Ok(memo.get(&id).cloned().unwrap_or_default())
    }
    /// Escape-time display (dark interior, seams by status) for the samples this generates.
    pub fn escape_time_display(&self) -> bool {
        self.nodes.iter().any(|n| matches!(n.op, Op::Samples | Op::Emit) && n.param(0) >= 0.5)
    }
    /// Whether the pipeline animates with time (has a Time node and is in use).
    pub fn uses_time(&self) -> bool {
        self.enabled && self.nodes.iter().any(|n| n.op == Op::Time)
    }
    /// Image projection does not need editor preview columns. A direct field mapping
    /// can gather XYZ in one pass instead of allocating/copying every source column.
    /// Nontrivial mappings and connected colour outputs keep the existing evaluator.
    pub fn project_xyz(&self, d: &Dataset) -> Result<Vec<[f64; 3]>, String> {
        let out = self.output().ok_or("No Output node")?.id;
        if !self.links.iter().any(|l| l.to == (out, 3)) {
            let mut fields = [None; 3];
            let mut direct = true;
            for (port, field) in fields.iter_mut().enumerate() {
                if let Some(link) = self.links.iter().find(|l| l.to == (out, port)) {
                    *field = match self.node(link.from.0) {
                        Some(n) if n.op == Op::Field && link.from.1 == 0 => Some((n.param(0) as usize).min(FIELDS.len() - 1)),
                        Some(n) if n.op == Op::Source && link.from.1 < FIELDS.len() => Some(link.from.1),
                        _ => { direct = false; break; }
                    };
                }
            }
            if direct {
                return Ok(d.rows.iter().map(|row| fields.map(|f| f.map(|f| row.fields[f]).unwrap_or(0.))).collect());
            }
        }
        self.evaluate(d).map(|(output, _)| output.xyz)
    }
    pub fn evaluate(&self, d: &Dataset) -> Result<(Outputs, Columns), String> {
        let mut memo: Columns = HashMap::new();
        let out = self.output().ok_or("No Output node")?.id;
        let mut visiting = vec![];
        self.eval_node(out, d, &mut memo, &mut visiting)?;
        // The generator already ran before mapping. Its loops and scratch values have
        // no dataset-column meaning; replaying them here can multiply generation work
        // by the sample count just to fill disconnected editor previews.
        let generated: HashSet<u32> = if crate::program::is_program(self) {
            crate::program::program_part(self).nodes.into_iter().map(|n| n.id).collect()
        } else {
            HashSet::new()
        };
        // Preview disconnected mapping nodes, preserving the existing editor behavior.
        for n in &self.nodes {
            if !memo.contains_key(&n.id) && !generated.contains(&n.id) {
                let _ = self.eval_node(n.id, d, &mut memo, &mut visiting);
            }
        }
        let rows = d.rows.len();
        let input = |port: usize| -> Option<Vec<f64>> {
            let l = self.links.iter().find(|l| l.to == (out, port))?;
            memo.get(&l.from.0).and_then(|o| o.get(l.from.1)).cloned()
        };
        let zero = vec![0.; rows];
        let (x, y, z) = (input(0).unwrap_or(zero.clone()), input(1).unwrap_or(zero.clone()), input(2).unwrap_or(zero));
        let xyz = (0..rows).map(|i| [x[i], y[i], z[i]]).collect();
        Ok((Outputs { xyz, color: input(3) }, memo))
    }
    fn eval_node(&self, id: u32, d: &Dataset, memo: &mut Columns, visiting: &mut Vec<u32>) -> Result<(), String> {
        if memo.contains_key(&id) {
            return Ok(());
        }
        if visiting.contains(&id) {
            return Err("The graph contains a loop".into());
        }
        visiting.push(id);
        let node = self.node(id).ok_or("Missing node")?.clone();
        let rows = d.rows.len();
        if node.op == Op::LoopEnd {
            let out = self.run_loop(&node, d, memo, visiting)?;
            visiting.pop();
            memo.insert(id, out);
            return Ok(());
        }
        let count = node.input_count();
        let mut inputs: Vec<Vec<f64>> = Vec::with_capacity(count);
        for port in 0..count {
            match self.links.iter().find(|l| l.to == (id, port)) {
                Some(l) => {
                    self.eval_node(l.from.0, d, memo, visiting)?;
                    let col = memo.get(&l.from.0).and_then(|o| o.get(l.from.1)).cloned().unwrap_or_else(|| vec![f64::NAN; rows]);
                    inputs.push(col);
                }
                None => inputs.push(vec![node.defaults.get(port).copied().unwrap_or(0.); rows]),
            }
        }
        let connected: Vec<bool> = (0..count).map(|p| self.links.iter().any(|l| l.to == (id, p))).collect();
        // Variables: Get and $$name read the named Variable's value.
        let var_col = |name: &str, memo: &mut Columns, visiting: &mut Vec<u32>| -> Result<Vec<f64>, String> {
            let (v, port) = self.var_source(name).ok_or_else(|| format!("no Variable named {name}"))?;
            self.eval_node(v, d, memo, visiting)?;
            Ok(memo.get(&v).and_then(|o| o.get(port)).cloned().unwrap_or_else(|| vec![f64::NAN; rows]))
        };
        if node.op == Op::Get {
            let col = var_col(&node.text, memo, visiting)?;
            visiting.pop();
            memo.insert(id, vec![col]);
            return Ok(());
        }
        if node.op == Op::Expression {
            for g in expr::global_vars(&node.text) {
                inputs.push(var_col(&g, memo, visiting)?);
            }
        }
        let outputs = apply(&node, &inputs, &connected, d, &self.nd_weights)?;
        visiting.pop();
        memo.insert(id, outputs);
        Ok(())
    }
    /// The Loop Start a Loop End belongs to (same declaration name).
    pub fn loop_start(&self, end: &Node) -> Option<&Node> {
        let name = end.loop_decl().0;
        self.nodes.iter().find(|n| n.op == Op::LoopStart && n.loop_decl().0 == name)
    }
    /// The body of a loop: nodes that depend on its Loop Start and feed its Loop End.
    fn loop_body(&self, start: u32, end: u32) -> Vec<u32> {
        let mut down = vec![start];
        let mut k = 0;
        while k < down.len() {
            let id = down[k];
            for l in self.links.iter().filter(|l| l.from.0 == id) {
                if l.to.0 != end && !down.contains(&l.to.0) {
                    down.push(l.to.0);
                }
            }
            k += 1;
        }
        let mut up = vec![end];
        let mut k = 0;
        while k < up.len() {
            let id = up[k];
            for l in self.links.iter().filter(|l| l.to.0 == id) {
                if !up.contains(&l.from.0) {
                    up.push(l.from.0);
                }
            }
            k += 1;
        }
        down.into_iter().filter(|id| *id == start || up.contains(id)).collect()
    }
    /// Run a loop block: the body once per step for every sample still going.
    fn run_loop(&self, end: &Node, d: &Dataset, memo: &mut Columns, visiting: &mut Vec<u32>) -> Result<Vec<Vec<f64>>, String> {
        let rows = d.rows.len();
        let start = self.loop_start(end).ok_or_else(|| format!("Loop end “{}” has no Loop start with that name", end.text))?.clone();
        let vars = start.loop_decl().1;
        if end.loop_decl().1 != vars {
            return Err(format!("Loop “{}”: start and end must declare the same values", start.loop_decl().0));
        }
        let input = |node: &Node, port: usize, memo: &mut Columns, visiting: &mut Vec<u32>| -> Result<Option<Vec<f64>>, String> {
            match self.links.iter().find(|l| l.to == (node.id, port)) {
                Some(l) => {
                    self.eval_node(l.from.0, d, memo, visiting)?;
                    Ok(Some(memo.get(&l.from.0).and_then(|o| o.get(l.from.1)).cloned().unwrap_or_else(|| vec![f64::NAN; rows])))
                }
                None => Ok(None),
            }
        };
        let count = input(&start, 0, memo, visiting)?.unwrap_or_else(|| vec![start.defaults.first().copied().unwrap_or(0.); rows]);
        let mut state: Vec<Vec<f64>> = (0..vars.len()).map(|v| Ok(input(&start, 1 + v, memo, visiting)?.unwrap_or_else(|| vec![start.defaults.get(1 + v).copied().unwrap_or(0.); rows]))).collect::<Result<_, String>>()?;
        let body = self.loop_body(start.id, end.id);
        let mut k = vec![0.; rows];
        let mut active: Vec<bool> = count.iter().map(|c| *c > 0.).collect();
        let max = count.iter().filter(|c| c.is_finite()).fold(0f64, |a, b| a.max(*b)).min(1e7) as usize;
        for it in 0..max {
            for (r, a) in active.iter_mut().enumerate() {
                if (it as f64) >= count[r] {
                    *a = false;
                }
            }
            if !active.iter().any(|a| *a) {
                break;
            }
            LOOP_CTX.with(|c| c.borrow_mut().insert(start.id, (state.clone(), it as f64)));
            for b in &body {
                memo.remove(b);
            }
            let cont = input(end, 0, memo, visiting)?;
            let next: Vec<Option<Vec<f64>>> = (0..vars.len()).map(|v| input(end, 1 + v, memo, visiting)).collect::<Result<_, String>>()?;
            for r in 0..rows {
                if !active[r] {
                    continue;
                }
                if cont.as_ref().is_some_and(|c| !(c[r] > 0.5)) {
                    active[r] = false;
                    continue;
                }
                for (v, col) in next.iter().enumerate() {
                    if let Some(col) = col {
                        state[v][r] = col[r];
                    }
                }
                k[r] += 1.;
            }
        }
        LOOP_CTX.with(|c| c.borrow_mut().remove(&start.id));
        for b in &body {
            memo.remove(b);
        }
        state.push(k);
        Ok(state)
    }
    /// Human-readable formula for each output, for the exported equation.
    pub fn describe(&self) -> String {
        let Some(out) = self.output() else { return "invalid graph".into() };
        let mut parts = vec![];
        for (k, name) in ["X", "Y", "Z", "colour"].iter().enumerate() {
            if self.links.iter().any(|l| l.to == (out.id, k)) {
                parts.push(format!("{name} = {}", self.formula(out.id, k, 0)));
            }
        }
        format!("node graph: {}", parts.join("; "))
    }
    fn formula(&self, node: u32, port: usize, depth: usize) -> String {
        if depth > 12 {
            return "…".into();
        }
        let Some(l) = self.links.iter().find(|l| l.to == (node, port)) else {
            return format!("{}", self.node(node).and_then(|n| n.defaults.get(port)).copied().unwrap_or(0.));
        };
        let Some(n) = self.node(l.from.0) else { return "?".into() };
        let s = n.op.spec();
        let args: Vec<String> = (0..n.input_count()).map(|p| self.formula(n.id, p, depth + 1)).collect();
        match n.op {
            Op::Field => FIELDS[n.param(0) as usize % FIELDS.len()].to_string(),
            Op::Constant => format!("{}", n.param(0)),
            Op::Expression => format!("({})[a={}]", n.text, args.first().cloned().unwrap_or_default()),
            Op::Var | Op::Get => format!("$${}", n.text),
            _ => {
                let names = n.output_names();
                let out = if names.len() > 1 { format!(".{}", names.get(l.from.1).map_or("?", |s| s.as_str())) } else { String::new() };
                format!("{}({}){}", s.title.to_lowercase().replace(' ', "_"), args.join(", "), out)
            }
        }
    }
}

fn stats(x: &[f64]) -> (f64, f64, f64, f64) {
    let (mut sum, mut n, mut lo, mut hi) = (0f64, 0f64, f64::INFINITY, f64::NEG_INFINITY);
    for &v in x {
        if v.is_finite() {
            sum += v;
            n += 1.;
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    let mean = sum / n.max(1.);
    let var = x.iter().filter(|v| v.is_finite()).map(|v| (v - mean).powi(2)).sum::<f64>() / n.max(1.);
    (mean, var.sqrt(), lo, hi)
}
fn map1(a: &[f64], f: impl Fn(f64) -> f64) -> Vec<Vec<f64>> {
    vec![a.iter().map(|&x| f(x)).collect()]
}
fn map2(a: &[f64], b: &[f64], f: impl Fn(f64, f64) -> f64) -> Vec<Vec<f64>> {
    vec![a.iter().zip(b).map(|(&x, &y)| f(x, y)).collect()]
}
fn complex(n: usize, f: impl Fn(usize) -> (f64, f64)) -> Vec<Vec<f64>> {
    let (mut re, mut im) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for i in 0..n {
        let (a, b) = f(i);
        re.push(a);
        im.push(b);
    }
    vec![re, im]
}
fn apply(node: &Node, x: &[Vec<f64>], connected: &[bool], d: &Dataset, weights: &[[f64; 3]]) -> Result<Vec<Vec<f64>>, String> {
    use Op::*;
    let n = d.rows.len();
    let p = |k| node.param(k);
    Ok(match node.op {
        Source => (0..FIELDS.len()).map(|f| d.rows.iter().map(|r| r.fields[f]).collect()).collect(),
        Grid => {
            let (nx, ny) = (p(0).max(1.) as usize, p(1).max(1.) as usize);
            let at = |i: usize, lo: f64, hi: f64, count: usize| lo + (hi - lo) * i as f64 / (count - 1) as f64;
            let mut out: Vec<Vec<f64>> = (0..4).map(|_| Vec::with_capacity(n)).collect();
            for k in 0..n {
                let (i, j) = (k % nx, k / nx);
                out[0].push(at(i, p(2), p(3), nx));
                out[1].push(at(j, p(4), p(5), ny));
                out[2].push(i as f64);
                out[3].push(j as f64);
            }
            out
        }
        Sequence => {
            let count = p(0).max(1.) as usize;
            let at = |i: usize, lo: f64, hi: f64| lo + (hi - lo) * i as f64 / (count - 1) as f64;
            vec![(0..n).map(|k| at(k, p(1), p(2))).collect(), (0..n).map(|k| k as f64).collect()]
        }
        Zeta => {
            let terms = p(0).clamp(4., 4096.) as usize;
            let mut re = Vec::with_capacity(n);
            let mut im = Vec::with_capacity(n);
            for i in 0..n {
                let z = crate::math::zeta(num_complex::Complex64::new(x[0][i], x[1][i]), terms);
                re.push(z.re);
                im.push(z.im);
            }
            vec![re, im]
        }
        Samples | Surface => vec![],
        IfStart | IfEnd | ArrayNew | ArrayGet | ArraySet | ArrayLen | Emit | EmitFace | IntConst | IntOp | IntToFloat | FloatToInt => vec![vec![f64::NAN; n]; node.output_count().max(1)],
        Compare => {
            let t = |c: bool| f64::from(u8::from(c));
            vec![(0..n).map(|i| match p(0).round() as i64 { 0 => t(x[0][i] > x[1][i]), 1 => t(x[0][i] < x[1][i]), 2 => t(x[0][i] >= x[1][i]), 3 => t(x[0][i] <= x[1][i]), _ => t(x[0][i] == x[1][i]) }).collect()]
        }
        Select => vec![(0..n).map(|i| if x[0][i] > 0.5 { x[1][i] } else { x[2][i] }).collect()],
        Logic => vec![(0..n).map(|i| {
            let (a, b) = (x[0][i] > 0.5, x[1][i] > 0.5);
            f64::from(u8::from(match p(0).round() as i64 { 0 => a && b, 1 => a || b, 2 => !a, _ => a != b }))
        }).collect()],
        LoopEnd => vec![],
        LoopStart => {
            // Inside a running loop: the current values; otherwise the initial ones (preview).
            match LOOP_CTX.with(|c| c.borrow().get(&node.id).cloned()) {
                Some((state, k)) => std::iter::once(vec![k; n]).chain(state).collect(),
                None => std::iter::once(vec![0.; n]).chain(x[1..].iter().cloned()).collect(),
            }
        }
        Random => {
            let kind = p(0).round().clamp(0., 2.) as u8;
            // The seed may be typed exactly as text (64-bit seeds do not fit a number setting).
            let seed = node.text.trim().parse::<u64>().unwrap_or(p(1).max(0.) as u64);
            let max = x[0].iter().filter(|v| v.is_finite() && **v >= 0.).fold(0f64, |a, b| a.max(*b)).min(5e7) as usize;
            let mut vals = vec![];
            stream(kind, seed, max, &mut vals);
            let pick = |i: usize| if x[0][i].is_finite() && x[0][i] >= 0. { vals[x[0][i] as usize] } else { (f64::NAN, f64::NAN) };
            vec![(0..n).map(|i| pick(i).0).collect(), (0..n).map(|i| pick(i).1).collect()]
        }
        CPowF => complex(n, |i| {
            let z = num_complex::Complex64::new(x[0][i], x[1][i]).powf(x[2][i]);
            (z.re, z.im)
        }),
        Volume => {
            let m = p(0).max(2.) as usize;
            let e = p(4);
            let h = 2. * e / (m - 1) as f64;
            let mut out: Vec<Vec<f64>> = (0..3).map(|_| Vec::with_capacity(n)).collect();
            for id in 0..n {
                out[0].push(p(1) - e + (id % m) as f64 * h);
                out[1].push(p(2) - e + ((id / m) % m) as f64 * h);
                out[2].push(p(3) - e + (id / (m * m)) as f64 * h);
            }
            out
        }
        Field => {
            let f = (p(0) as usize).min(FIELDS.len() - 1);
            vec![d.rows.iter().map(|r| r.fields[f]).collect()]
        }
        Constant => vec![vec![p(0); n]],
        Index => vec![(0..n).map(|i| i as f64 / (n.max(2) - 1) as f64).collect(), (0..n).map(|i| i as f64).collect()],
        Add => map2(&x[0], &x[1], |a, b| a + b),
        Sub => map2(&x[0], &x[1], |a, b| a - b),
        Mul => map2(&x[0], &x[1], |a, b| a * b),
        Div => map2(&x[0], &x[1], |a, b| if b == 0. { f64::NAN } else { a / b }),
        Pow => map2(&x[0], &x[1], f64::powf),
        Min => map2(&x[0], &x[1], f64::min),
        Max => map2(&x[0], &x[1], f64::max),
        Mod => map2(&x[0], &x[1], |a, b| if b == 0. { f64::NAN } else { a.rem_euclid(b) }),
        Atan2 => map2(&x[0], &x[1], f64::atan2),
        Hypot => map2(&x[0], &x[1], f64::hypot),
        Neg => map1(&x[0], |a| -a),
        Abs => map1(&x[0], f64::abs),
        Sin => map1(&x[0], f64::sin),
        Cos => map1(&x[0], f64::cos),
        Tan => map1(&x[0], f64::tan),
        Tanh => map1(&x[0], f64::tanh),
        Exp => map1(&x[0], f64::exp),
        Ln => map1(&x[0], |a| if a > 0. { a.ln() } else { f64::NAN }),
        SignedLog => map1(&x[0], |a| a.signum() * a.abs().ln_1p()),
        Sqrt => map1(&x[0], |a| if a >= 0. { a.sqrt() } else { f64::NAN }),
        Floor => map1(&x[0], f64::floor),
        Fract => map1(&x[0], |a| a - a.floor()),
        Sign => map1(&x[0], |a| if a == 0. { 0. } else { a.signum() }),
        Mix => vec![(0..n).map(|i| x[0][i] * (1. - x[2][i]) + x[1][i] * x[2][i]).collect()],
        Remap => {
            let (a, b, c, e) = (p(0), p(1), p(2), p(3));
            map1(&x[0], |v| if b == a { c } else { c + (v - a) / (b - a) * (e - c) })
        }
        Clamp => map1(&x[0], |v| v.clamp(p(0).min(p(1)), p(0).max(p(1)))),
        Smoothstep => {
            let (a, b) = (p(0), p(1));
            map1(&x[0], |v| {
                let t = if b == a { (v >= a) as i32 as f64 } else { ((v - a) / (b - a)).clamp(0., 1.) };
                t * t * (3. - 2. * t)
            })
        }
        Normalize => {
            let (mean, sd, _, _) = stats(&x[0]);
            map1(&x[0], |v| (v - mean) / if sd > 1e-15 { sd } else { 1. })
        }
        Rescale => {
            let (_, _, lo, hi) = stats(&x[0]);
            map1(&x[0], |v| if hi > lo { (v - lo) / (hi - lo) } else { 0. })
        }
        Rank => {
            let mut idx: Vec<usize> = (0..n).filter(|&i| x[0][i].is_finite()).collect();
            idx.sort_by(|&a, &b| x[0][a].total_cmp(&x[0][b]));
            let mut out = vec![f64::NAN; n];
            let m = idx.len().max(2) - 1;
            for (r, &i) in idx.iter().enumerate() {
                out[i] = r as f64 / m as f64;
            }
            vec![out]
        }
        CMul => complex(n, |i| {
            let (a, b, c, e) = (x[0][i], x[1][i], x[2][i], x[3][i]);
            (a * c - b * e, a * e + b * c)
        }),
        CDiv => complex(n, |i| {
            let (a, b, c, e) = (x[0][i], x[1][i], x[2][i], x[3][i]);
            let den = c * c + e * e;
            if den == 0. { (f64::NAN, f64::NAN) } else { ((a * c + b * e) / den, (b * c - a * e) / den) }
        }),
        CPow => {
            let k = p(0);
            complex(n, |i| {
                let (r, t) = (x[0][i].hypot(x[1][i]), x[1][i].atan2(x[0][i]));
                if r == 0. { (0., 0.) } else { let rk = r.powf(k); (rk * (k * t).cos(), rk * (k * t).sin()) }
            })
        }
        CExp => complex(n, |i| {
            let e = x[0][i].exp();
            (e * x[1][i].cos(), e * x[1][i].sin())
        }),
        CLog => complex(n, |i| {
            let r = x[0][i].hypot(x[1][i]);
            if r == 0. { (f64::NAN, f64::NAN) } else { (r.ln(), x[1][i].atan2(x[0][i])) }
        }),
        Rotate2 => {
            let extra = |i: usize| x.get(2).map_or(0., |v| v[i]);
            complex(n, |i| {
                let (s, c) = (p(0) + extra(i)).sin_cos();
                (c * x[0][i] - s * x[1][i], s * x[0][i] + c * x[1][i])
            })
        }
        Rotate3 => {
            let extra = |k: usize, i: usize| x.get(3 + k).map_or(0., |v| v[i]);
            let mut out = vec![Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n)];
            for i in 0..n {
                let (sy, cy) = (p(0) + extra(0, i)).sin_cos();
                let (sp, cp) = (p(1) + extra(1, i)).sin_cos();
                let (sr, cr) = (p(2) + extra(2, i)).sin_cos();
                let (a, b, c) = (x[0][i], x[1][i], x[2][i]);
                // roll about z, pitch about x, yaw about y
                let (a, b) = (cr * a - sr * b, sr * a + cr * b);
                let (b, c) = (cp * b - sp * c, sp * b + cp * c);
                let (a, c) = (cy * a + sy * c, -sy * a + cy * c);
                out[0].push(a);
                out[1].push(b);
                out[2].push(c);
            }
            out
        }
        Scale3 => (0..3).map(|k| x[k].iter().enumerate().map(|(i, v)| v * (p(k) + x.get(3 + k).map_or(0., |e| e[i]))).collect()).collect(),
        Translate3 => (0..3).map(|k| x[k].iter().enumerate().map(|(i, v)| v + p(k) + x.get(3 + k).map_or(0., |e| e[i])).collect()).collect(),
        Time => {
            let s = time() * p(0);
            let period = if p(1).abs() > 1e-9 { p(1) } else { 1. };
            let l = (s / period).rem_euclid(1.);
            let a = std::f64::consts::TAU * l;
            vec![vec![s; n], vec![l; n], vec![a.sin(); n], vec![a.cos(); n]]
        }
        Reroute => vec![x[0].clone()],
        Var => vec![if connected.first().copied().unwrap_or(false) { x[0].clone() } else { vec![p(0); n] }],
        Get => vec![vec![f64::NAN; n]],
        Iterate => {
            let prog = crate::formula::Program::parse(&node.text)?;
            let fixed = p(0).clamp(1., 1e6) as usize;
            let per_row = connected.get(4).copied().unwrap_or(false);
            let r = p(1).max(1e-6);
            let b2 = r * r;
            let mut stack = prog.stack();
            let mut out: Vec<Vec<f64>> = (0..7).map(|_| Vec::with_capacity(n)).collect();
            for i in 0..n {
                let limit = if per_row { x[4][i].clamp(0., 1e6) as usize } else { fixed };
                let c = num_complex::Complex64::new(x[0][i], x[1][i]);
                let mut z = num_complex::Complex64::new(x[2][i], x[3][i]);
                let mut k = 0;
                while k < limit {
                    let r = z.norm_sqr();
                    if r > b2 || !r.is_finite() {
                        break;
                    }
                    z = prog.eval_at(k, z, c, &mut stack);
                    k += 1;
                }
                let r = z.norm();
                let escaped = k < limit && r.is_finite();
                // Smooth (continuous) count: k + 1 − log₂(ln|z|).
                let smooth = if escaped && r > 1. { k as f64 + 1. - (r.ln().max(1e-300)).log2() } else { k as f64 };
                out[0].push(smooth);
                out[1].push(z.re);
                out[2].push(z.im);
                out[3].push(r);
                // As the native sources: escaped exactly when |z|² ends above the radius².
                out[4].push(if z.norm_sqr() > b2 { 0. } else { 1. });
                out[5].push(k as f64);
                out[6].push(z.arg());
            }
            out
        }
        ToPolar => complex(n, |i| (x[0][i].hypot(x[1][i]), x[1][i].atan2(x[0][i]))),
        FromPolar => complex(n, |i| (x[0][i] * x[1][i].cos(), x[0][i] * x[1][i].sin())),
        ToSpherical => {
            let mut out = vec![Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n)];
            for i in 0..n {
                let (a, b, c) = (x[0][i], x[1][i], x[2][i]);
                let r = (a * a + b * b + c * c).sqrt();
                out[0].push(r);
                out[1].push(if r == 0. { 0. } else { (c / r).clamp(-1., 1.).acos() });
                out[2].push(b.atan2(a));
            }
            out
        }
        FromSpherical => {
            let mut out = vec![Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n)];
            for i in 0..n {
                let (r, t, f) = (x[0][i], x[1][i], x[2][i]);
                out[0].push(r * t.sin() * f.cos());
                out[1].push(r * t.sin() * f.sin());
                out[2].push(r * t.cos());
            }
            out
        }
        ProjectNd => {
            let defaults = crate::nd::Projection::default().weights;
            let w: Vec<[f64; 3]> = (0..3).map(|k| weights.get(k).copied().unwrap_or(defaults[k])).collect();
            let (mode, strength, distance) = (p(0).round() as i32, p(1), p(2).max(1e-6));
            let mut out = vec![x[0].clone(), x[1].clone(), x[2].clone()];
            for i in 0..n {
                for k in 0..3 {
                    if !connected.get(3 + k).copied().unwrap_or(false) {
                        continue;
                    }
                    let h = x[3 + k][i];
                    if mode == 1 {
                        let den = distance - h;
                        let s = if den.is_finite() && den > 0.05 { distance / den } else { f64::NAN };
                        for a in 0..3 {
                            out[a][i] *= s;
                        }
                    } else {
                        for a in 0..3 {
                            out[a][i] += strength * w[k][a] * h;
                        }
                    }
                }
            }
            out
        }
        Expression => {
            let e = expr::parse_program(&node.text)?;
            // Columns after "value": every scratch slot (the $locals, which are output pins,
            // then the $$variables, which are read by name).
            let mut defs = vec![Vec::with_capacity(n); e.slots];
            let scratch = vec![std::cell::Cell::new(f64::NAN); e.slots];
            let mut out = Vec::with_capacity(n);
            let ndollar = expr::dollar_vars(&node.text).len();
            let mut extra = vec![0.; ndollar];
            let mut globals = vec![0.; x.len().saturating_sub(4 + ndollar)];
            for i in 0..n {
                let f = &d.rows[i].fields;
                for (k, v) in extra.iter_mut().enumerate() {
                    *v = x[4 + k][i];
                }
                for (k, v) in globals.iter_mut().enumerate() {
                    *v = x[4 + ndollar + k][i];
                }
                let vars = expr::Vars { inputs: [x[0][i], x[1][i], x[2][i], x[3][i]], fields: *f, index: i as f64 / (n.max(2) - 1) as f64, extra: &extra, globals: &globals, scratch: &scratch };
                out.push(e.run(&vars));
                for (k, col) in defs.iter_mut().enumerate() {
                    col.push(scratch[k].get());
                }
            }
            let mut cols = vec![out];
            cols.extend(defs);
            cols
        }
        Output => vec![],
    })
}

/// A small, safe arithmetic language for Expression nodes (no loops, no I/O).
pub mod expr {
    #[derive(Debug, Clone)]
    pub enum E {
        Num(f64),
        Var(usize),
        Neg(Box<E>),
        Bin(char, Box<E>, Box<E>),
        Call(&'static str, Vec<E>),
    }
    pub struct Vars<'a> {
        pub inputs: [f64; 4],
        pub fields: [f64; 10],
        pub index: f64,
        /// Values of the `$name` pins, in order of first appearance.
        pub extra: &'a [f64],
        /// Values of the `$$name` graph variables, in order of first appearance.
        pub globals: &'a [f64],
        /// Locals and defined variables of a multi-statement formula.
        pub scratch: &'a [std::cell::Cell<f64>],
    }
    pub fn valid_name(s: &str) -> bool {
        let b = s.as_bytes();
        !b.is_empty() && b.len() <= 40 && !b[0].is_ascii_digit() && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
    }
    /// Scan `$name` (single) or `$$name` (double) references, first-appearance order.
    fn scan(text: &str, double: bool) -> Vec<String> {
        let b = text.as_bytes();
        let mut out: Vec<String> = vec![];
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'$' {
                let dd = i + 1 < b.len() && b[i + 1] == b'$';
                let s = i + 1 + usize::from(dd);
                let mut j = s;
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                    j += 1;
                }
                if dd == double && j > s && !b[s].is_ascii_digit() {
                    let name = text[s..j].to_ascii_lowercase();
                    if !out.contains(&name) {
                        out.push(name);
                    }
                }
                i = j.max(i + 1);
            } else {
                i += 1;
            }
        }
        out
    }
    /// One `set $x = …` / `$$x = …` statement's target: (double $, name), or None for a
    /// plain expression line.
    fn target(stmt: &str) -> Option<(bool, String, &str)> {
        let s = stmt.trim();
        let s = if s.len() > 4 && s[..4].eq_ignore_ascii_case("set ") { s[4..].trim_start() } else { s };
        let rest = s.strip_prefix('$')?;
        let (double, rest) = match rest.strip_prefix('$') {
            Some(r) => (true, r),
            None => (false, rest),
        };
        let len = rest.bytes().take_while(|c| c.is_ascii_alphanumeric() || *c == b'_').count();
        let after = rest[len..].trim_start();
        let rhs = after.strip_prefix('=')?;
        (len > 0).then(|| (double, rest[..len].to_ascii_lowercase(), rhs))
    }
    /// A formula's statements (split on `;` and new lines, blanks skipped).
    pub fn statements(text: &str) -> Vec<&str> {
        text.split([';', '\n']).filter(|s| !s.trim().is_empty()).collect()
    }
    /// Names assigned in a formula: (locals `$x`, graph variables `$$x`), first-assignment order.
    pub fn assigned(text: &str) -> (Vec<String>, Vec<String>) {
        let (mut l, mut g) = (vec![], vec![]);
        for s in statements(text) {
            if let Some((double, name, _)) = target(s) {
                let v: &mut Vec<String> = if double { &mut g } else { &mut l };
                if !v.contains(&name) && v.len() < MAX_DOLLAR {
                    v.push(name);
                }
            }
        }
        (l, g)
    }
    /// The graph variables this formula defines (`set $$x = …`): extra outputs of the node.
    pub fn defined_globals(text: &str) -> Vec<String> {
        assigned(text).1
    }
    /// The `$$name` graph variables a formula reads (not counting ones it defines itself).
    pub fn global_vars(text: &str) -> Vec<String> {
        let own = assigned(text).1;
        scan(text, true).into_iter().filter(|n| !own.contains(n)).collect()
    }
    /// A formula with statements: assignments run in order, then the result line.
    pub struct Program {
        pub stmts: Vec<(usize, E)>,
        pub result: E,
        /// Scratch slots: locals first, then defined graph variables.
        pub slots: usize,
    }
    pub fn parse_program(text: &str) -> Result<Program, String> {
        if text.len() > 20000 {
            return Err("expression too long".into());
        }
        let (locals, defines) = assigned(text);
        let extras = dollar_vars(text);
        let globals = global_vars(text);
        let mut stmts = vec![];
        let mut result = None;
        for s in statements(text) {
            let (slot, rhs) = match target(s) {
                Some((double, name, rhs)) => {
                    let k = if double { locals.len() + defines.iter().position(|x| *x == name).unwrap() } else { locals.iter().position(|x| *x == name).unwrap() };
                    (Some(k), rhs)
                }
                None => (None, s),
            };
            let mut p = P { s: rhs.as_bytes(), i: 0, extras: extras.clone(), globals: globals.clone(), locals: locals.clone(), defines: defines.clone() };
            let e = p.sum(0)?;
            p.ws();
            if p.i != p.s.len() {
                return Err(format!("unexpected “{}”", &rhs[p.i..]));
            }
            match slot {
                Some(k) => stmts.push((k, e)),
                None => result = Some(e),
            }
        }
        // Without a plain result line, the value is the last assignment's.
        let result = match result {
            Some(r) => r,
            None => match stmts.last() {
                Some((k, _)) => E::Var(300 + *k),
                None => return Err("empty expression".into()),
            },
        };
        Ok(Program { stmts, result, slots: locals.len() + defines.len() })
    }
    impl Program {
        /// Run for one sample: returns the result and fills `scratch` (locals, then defines).
        pub fn run(&self, v: &Vars<'_>) -> f64 {
            for (k, e) in &self.stmts {
                let x = e.eval(v);
                v.scratch[*k].set(x);
            }
            self.result.eval(v)
        }
    }
    /// Replace `$$old` with `$$new` in a formula (whole names only).
    pub fn rename_global(text: &str, old: &str, new: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(k) = rest.find("$$") {
            out += &rest[..k];
            let after = &rest[k + 2..];
            let len = after.bytes().take_while(|c| c.is_ascii_alphanumeric() || *c == b'_').count();
            out += "$$";
            out += if after[..len].eq_ignore_ascii_case(old) { new } else { &after[..len] };
            rest = &after[len..];
        }
        out + rest
    }
    /// Most `$name` pins one Expression may have.
    pub const MAX_DOLLAR: usize = 128;
    /// The `$name` variables in a formula (letters, digits, `_`), first appearance order.
    pub fn dollar_vars(text: &str) -> Vec<String> {
        let own = assigned(text).0;
        scan(text, false).into_iter().filter(|n| !own.contains(n)).collect()
    }
    // Variable slots: 0-3 inputs a-d, 4-13 fields, 14 index, 15 time.
    const NAMES: [(&str, usize); 20] = [
        ("a", 0), ("b", 1), ("c", 2), ("d", 3), ("x", 0), ("re", 4), ("im", 5), ("ore", 6), ("oim", 7), ("mag", 8), ("phase", 9), ("n", 10), ("param", 11), ("diag", 12), ("pz", 13), ("i", 14), ("t", 14), ("y", 1), ("z", 2), ("time", 15),
    ];
    const FUNCS: [(&str, usize); 37] = [
        ("gt", 2), ("lt", 2), ("ge", 2), ("le", 2), ("select", 3), ("finite", 1), ("eq", 2), ("powi", 2), ("isnan", 1), ("isinf", 1), ("totallt", 2),
        ("sin", 1), ("cos", 1), ("tan", 1), ("asin", 1), ("acos", 1), ("atan", 1), ("sinh", 1), ("cosh", 1), ("tanh", 1), ("exp", 1), ("ln", 1), ("log10", 1), ("sqrt", 1), ("abs", 1), ("floor", 1), ("ceil", 1), ("fract", 1), ("sign", 1), ("atan2", 2), ("min", 2), ("max", 2), ("pow", 2), ("hypot", 2), ("mod", 2), ("clamp", 3), ("mix", 3),
    ];
    struct P<'a> {
        s: &'a [u8],
        i: usize,
        extras: Vec<String>,
        globals: Vec<String>,
        locals: Vec<String>,
        defines: Vec<String>,
    }
    pub fn parse(text: &str) -> Result<E, String> {
        if text.len() > 20000 {
            return Err("expression too long".into());
        }
        let extras = dollar_vars(text);
        let globals = global_vars(text);
        if text.contains('$') && extras.is_empty() && globals.is_empty() {
            return Err("$ must be followed by a name, e.g. $speed (a pin) or $$speed (a graph variable)".into());
        }
        let mut p = P { s: text.as_bytes(), i: 0, extras, globals, locals: vec![], defines: vec![] };
        let e = p.sum(0)?;
        p.ws();
        if p.i != p.s.len() {
            return Err(format!("unexpected “{}”", &text[p.i..]));
        }
        Ok(e)
    }
    impl P<'_> {
        fn ws(&mut self) {
            while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
        }
        fn peek(&mut self) -> Option<u8> {
            self.ws();
            self.s.get(self.i).copied()
        }
        fn sum(&mut self, depth: usize) -> Result<E, String> {
            if depth > 64 {
                return Err("expression nested too deeply".into());
            }
            let mut l = self.product(depth)?;
            while let Some(c @ (b'+' | b'-')) = self.peek() {
                self.i += 1;
                let r = self.product(depth)?;
                l = E::Bin(c as char, Box::new(l), Box::new(r));
            }
            Ok(l)
        }
        fn product(&mut self, depth: usize) -> Result<E, String> {
            let mut l = self.unary(depth)?;
            while let Some(c @ (b'*' | b'/' | b'%')) = self.peek() {
                self.i += 1;
                let r = self.unary(depth)?;
                l = E::Bin(c as char, Box::new(l), Box::new(r));
            }
            Ok(l)
        }
        fn unary(&mut self, depth: usize) -> Result<E, String> {
            if self.peek() == Some(b'-') {
                self.i += 1;
                return Ok(E::Neg(Box::new(self.unary(depth)?)));
            }
            if self.peek() == Some(b'+') {
                self.i += 1;
            }
            let base = self.atom(depth)?;
            if self.peek() == Some(b'^') {
                self.i += 1;
                let exp = self.unary(depth)?; // right-associative
                return Ok(E::Bin('^', Box::new(base), Box::new(exp)));
            }
            Ok(base)
        }
        fn atom(&mut self, depth: usize) -> Result<E, String> {
            match self.peek() {
                Some(b'(') => {
                    self.i += 1;
                    let e = self.sum(depth + 1)?;
                    if self.peek() != Some(b')') {
                        return Err("missing ‘)’".into());
                    }
                    self.i += 1;
                    Ok(e)
                }
                Some(c) if c.is_ascii_digit() || c == b'.' => {
                    let start = self.i;
                    while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.') {
                        self.i += 1;
                    }
                    if self.i < self.s.len() && matches!(self.s[self.i], b'e' | b'E') {
                        let save = self.i;
                        self.i += 1;
                        if self.i < self.s.len() && matches!(self.s[self.i], b'+' | b'-') {
                            self.i += 1;
                        }
                        if self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                            while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                                self.i += 1;
                            }
                        } else {
                            self.i = save;
                        }
                    }
                    let t = std::str::from_utf8(&self.s[start..self.i]).unwrap();
                    t.parse().map(E::Num).map_err(|_| format!("bad number “{t}”"))
                }
                Some(b'$') => {
                    self.i += 1;
                    let double = self.s.get(self.i) == Some(&b'$');
                    if double {
                        self.i += 1;
                    }
                    let start = self.i;
                    while self.i < self.s.len() && (self.s[self.i].is_ascii_alphanumeric() || self.s[self.i] == b'_') {
                        self.i += 1;
                    }
                    let name = std::str::from_utf8(&self.s[start..self.i]).unwrap().to_ascii_lowercase();
                    if double {
                        if let Some(k) = self.defines.iter().position(|x| *x == name) {
                            return Ok(E::Var(300 + self.locals.len() + k));
                        }
                        return match self.globals.iter().position(|x| *x == name) {
                            Some(k) => Ok(E::Var(200 + k)),
                            None => Err("$$ must be followed by a variable name, e.g. $$speed".into()),
                        };
                    }
                    if let Some(k) = self.locals.iter().position(|x| *x == name) {
                        return Ok(E::Var(300 + k));
                    }
                    match self.extras.iter().position(|x| *x == name) {
                        Some(k) => Ok(E::Var(100 + k)),
                        None if name.is_empty() => Err("$ must be followed by a name, e.g. $speed".into()),
                        None => Err(format!("too many $ variables (at most {MAX_DOLLAR})")),
                    }
                }
                Some(c) if c.is_ascii_alphabetic() || c == b'_' => {
                    let start = self.i;
                    while self.i < self.s.len() && (self.s[self.i].is_ascii_alphanumeric() || self.s[self.i] == b'_') {
                        self.i += 1;
                    }
                    let name = std::str::from_utf8(&self.s[start..self.i]).unwrap().to_ascii_lowercase();
                    if self.peek() == Some(b'(') {
                        let (f, arity) = *FUNCS.iter().find(|f| f.0 == name).ok_or(format!("unknown function “{name}”"))?;
                        self.i += 1;
                        let mut args = vec![];
                        if self.peek() != Some(b')') {
                            loop {
                                args.push(self.sum(depth + 1)?);
                                if self.peek() == Some(b',') {
                                    self.i += 1;
                                } else {
                                    break;
                                }
                            }
                        }
                        if self.peek() != Some(b')') {
                            return Err("missing ‘)’".into());
                        }
                        self.i += 1;
                        if args.len() != arity {
                            return Err(format!("{f} takes {arity} argument(s)"));
                        }
                        return Ok(E::Call(f, args));
                    }
                    match name.as_str() {
                        "pi" => Ok(E::Num(std::f64::consts::PI)),
                        "e" => Ok(E::Num(std::f64::consts::E)),
                        "tau" => Ok(E::Num(std::f64::consts::TAU)),
                        _ => NAMES.iter().find(|v| v.0 == name).map(|v| E::Var(v.1)).ok_or(format!("unknown name “{name}”")),
                    }
                }
                Some(c) => Err(format!("unexpected ‘{}’", c as char)),
                None => Err("expression ends early".into()),
            }
        }
    }
    impl E {
        pub fn eval(&self, v: &Vars<'_>) -> f64 {
            match self {
                E::Num(x) => *x,
                E::Var(k) => match *k {
                    0..=3 => v.inputs[*k],
                    4..=13 => v.fields[*k - 4],
                    15 => super::time(),
                    k if k >= 300 => v.scratch.get(k - 300).map_or(f64::NAN, |c| c.get()),
                    k if k >= 200 => v.globals.get(k - 200).copied().unwrap_or(f64::NAN),
                    k if k >= 100 => v.extra.get(k - 100).copied().unwrap_or(f64::NAN),
                    _ => v.index,
                },
                E::Neg(a) => -a.eval(v),
                E::Bin(op, a, b) => {
                    let (a, b) = (a.eval(v), b.eval(v));
                    match op {
                        '+' => a + b,
                        '-' => a - b,
                        '*' => a * b,
                        '/' => a / b,
                        '%' => a.rem_euclid(b),
                        _ => a.powf(b),
                    }
                }
                E::Call(f, args) => {
                    let a: Vec<f64> = args.iter().map(|x| x.eval(v)).collect();
                    match *f {
                        "sin" => a[0].sin(),
                        "cos" => a[0].cos(),
                        "tan" => a[0].tan(),
                        "asin" => a[0].asin(),
                        "acos" => a[0].acos(),
                        "atan" => a[0].atan(),
                        "sinh" => a[0].sinh(),
                        "cosh" => a[0].cosh(),
                        "tanh" => a[0].tanh(),
                        "exp" => a[0].exp(),
                        "ln" => a[0].ln(),
                        "log10" => a[0].log10(),
                        "sqrt" => a[0].sqrt(),
                        "abs" => a[0].abs(),
                        "floor" => a[0].floor(),
                        "ceil" => a[0].ceil(),
                        "fract" => a[0] - a[0].floor(),
                        "sign" => if a[0] == 0. { 0. } else { a[0].signum() },
                        "atan2" => a[0].atan2(a[1]),
                        "min" => a[0].min(a[1]),
                        "max" => a[0].max(a[1]),
                        "pow" => a[0].powf(a[1]),
                        "hypot" => a[0].hypot(a[1]),
                        "mod" => a[0].rem_euclid(a[1]),
                        "clamp" => a[0].clamp(a[1].min(a[2]), a[1].max(a[2])),
                        "gt" => f64::from(u8::from(a[0] > a[1])),
                        "lt" => f64::from(u8::from(a[0] < a[1])),
                        "ge" => f64::from(u8::from(a[0] >= a[1])),
                        "le" => f64::from(u8::from(a[0] <= a[1])),
                        "select" => if a[0] > 0.5 { a[1] } else { a[2] },
                        "finite" => f64::from(u8::from(a[0].is_finite())),
                        "eq" => f64::from(u8::from(a[0] == a[1])),
                        "powi" => a[0].powi(a[1] as i32),
                        "isnan" => f64::from(u8::from(a[0].is_nan())),
                        "isinf" => f64::from(u8::from(a[0].is_infinite())),
                        "totallt" => f64::from(u8::from(a[0].total_cmp(&a[1]).is_lt())),
                        _ => a[0] * (1. - a[2]) + a[1] * a[2],
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{Settings, Source, Transform, generate};
    #[test]
    fn direct_projection_matches_column_evaluation_bit_for_bit() {
        let d = Dataset {
            rows: vec![crate::math::Sample {
                fields: [-0.0, 0.0, f64::from_bits(0x7ff8_0000_0000_0001), f64::INFINITY, f64::NEG_INFINITY, 1e-310, -1e300, 7., 8., 9.],
                status: "exploratory",
            }], ..Default::default()
        };
        let check = |g: &Graph, d: &Dataset| {
            let expected = g.evaluate(d).unwrap().0.xyz;
            let actual = g.project_xyz(d).unwrap();
            assert_eq!(expected.len(), actual.len());
            for (a, b) in expected.iter().zip(actual) { assert_eq!(a.map(f64::to_bits), b.map(f64::to_bits)); }
        };
        for axes in [[0, 1, 4], [9, 8, 7], [2, 2, 2]] {
            let t = Transform { axes, ..Default::default() };
            for mut g in [Graph::from_transform(&t), Graph::for_view(&t, Source::Mandelbrot)] {
                check(&g, &d);
                check(&g, &Dataset::default());
                let out = g.output().unwrap().id;
                g.links.retain(|l| l.to != (out, 0));
                g.nodes.iter_mut().find(|n| n.id == out).unwrap().defaults[0] = 99.;
                check(&g, &d); // Unconnected XYZ is zero, even with a nonzero pin default.
                let constant = g.add(Op::Constant, [0.; 2]);
                g.connect((constant, 0), (out, 0)).unwrap();
                check(&g, &d); // Nontrivial path falls back.
                g.connect((constant, 0), (out, 3)).unwrap();
                check(&g, &d); // Connected colour preserves full evaluator behavior.
            }
        }
    }
    fn data() -> Dataset {
        let mut c = Settings::default();
        c.resolution = 16;
        generate(&c).unwrap()
    }
    #[test]
    fn expressions_with_set_statements_define_locals_and_variables() {
        let d = data();
        let mut g = Graph::from_transform(&Transform::default());
        let out = g.output().unwrap().id;
        g.links.retain(|l| l.to.0 != out);
        let e = g.add(Op::Expression, [0., 0.]);
        // $a is local (no pin), $$apples is defined (an extra output), the last line is the value.
        g.nodes.iter_mut().find(|n| n.id == e).unwrap().text = "set $a = 1; set $$apples = 2 * b * $a
$$apples + 10".into();
        {
            let n = g.node(e).unwrap();
            assert_eq!(n.input_count(), 4, "set $a is an output, not an input pin");
            assert_eq!(n.output_names(), ["value", "$a"], "$$apples is global, not a pin");
        }
        g.nodes.iter_mut().find(|n| n.id == e).unwrap().defaults = vec![0., 3., 0., 0.];
        let get = g.add(Op::Get, [0., 100.]);
        g.nodes.iter_mut().find(|n| n.id == get).unwrap().text = "apples".into();
        let other = g.add(Op::Expression, [0., 200.]);
        g.nodes.iter_mut().find(|n| n.id == other).unwrap().text = "$$apples / 2".into();
        g.connect((e, 0), (out, 0)).unwrap();
        g.connect((get, 0), (out, 1)).unwrap();
        g.connect((other, 0), (out, 2)).unwrap();
        g.connect((e, 1), (out, 3)).unwrap();
        assert!(g.connect((e, 2), (other, 0)).is_err(), "no pin for $$apples");
        g.enabled = true;
        g.validate().unwrap();
        let (o, _) = g.evaluate(&d).unwrap();
        assert_eq!(o.xyz[0], [16., 6., 3.]);
        assert_eq!(o.color.unwrap()[0], 1., "the $a output pin");
        // Without a plain line the value is the last assignment; a Var of the same name clashes.
        let p = expr::parse_program("set $x = 4; $$y = $x * 2").unwrap();
        assert_eq!(p.slots, 2);
        let v = g.add(Op::Var, [0., 300.]);
        g.nodes.iter_mut().find(|n| n.id == v).unwrap().text = "apples".into();
        assert!(g.validate().is_err());
    }
    #[test]
    fn variables_are_read_by_get_and_double_dollar() {
        let d = data();
        let mut g = Graph::from_transform(&Transform::default());
        let out = g.output().unwrap().id;
        g.links.retain(|l| l.to.0 != out);
        let v = g.add(Op::Var, [0., 0.]);
        {
            let n = g.nodes.iter_mut().find(|n| n.id == v).unwrap();
            n.text = "speed".into();
            n.params = vec![2.];
        }
        let get = g.add(Op::Get, [0., 100.]);
        g.nodes.iter_mut().find(|n| n.id == get).unwrap().text = "speed".into();
        let e = g.add(Op::Expression, [0., 200.]);
        g.nodes.iter_mut().find(|n| n.id == e).unwrap().text = "$$speed*3 + $k".into();
        assert_eq!(g.node(e).unwrap().input_count(), 5, "$$ adds no pin, $k does");
        g.connect((get, 0), (out, 0)).unwrap();
        g.connect((e, 0), (out, 1)).unwrap();
        g.enabled = true;
        g.validate().unwrap();
        let (o, _) = g.evaluate(&d).unwrap();
        assert_eq!((o.xyz[0][0], o.xyz[0][1]), (2., 6.));
        // A wired value overrides the typed one.
        let k = g.add(Op::Constant, [0., 300.]);
        g.nodes.iter_mut().find(|n| n.id == k).unwrap().params = vec![5.];
        g.connect((k, 0), (v, 0)).unwrap();
        assert_eq!(g.evaluate(&d).unwrap().0.xyz[0][1], 15.);
        // Renaming follows every reference.
        g.rename_var("speed", "rate");
        assert_eq!(g.node(get).unwrap().text, "rate");
        assert_eq!(g.node(e).unwrap().text, "$$rate*3 + $k");
        g.validate().unwrap();
        // Unknown names and duplicates are refused.
        g.nodes.iter_mut().find(|n| n.id == get).unwrap().text = "nope".into();
        assert!(g.validate().is_err());
        g.nodes.iter_mut().find(|n| n.id == get).unwrap().text = "rate".into();
        let v2 = g.add(Op::Var, [0., 400.]);
        g.nodes.iter_mut().find(|n| n.id == v2).unwrap().text = "RATE".into();
        assert!(g.validate().is_err());
    }
    #[test]
    fn dollar_variables_become_input_pins() {
        assert_eq!(expr::dollar_vars("$aa*2 + $Pizza - $aa + $1x + 3$"), vec!["aa", "pizza"]);
        let d = data();
        let mut g = Graph::from_transform(&Transform::default());
        let out = g.output().unwrap().id;
        g.links.retain(|l| l.to.0 != out);
        let e = g.add(Op::Expression, [0., 0.]);
        g.nodes.last_mut().unwrap().text = "$aa*2 + $pizza".into();
        let n = g.node(e).unwrap();
        assert_eq!(n.input_names(), ["a", "b", "c", "d", "$aa", "$pizza"]);
        let (k3, k5) = (g.add(Op::Constant, [0., 0.]), g.add(Op::Constant, [0., 0.]));
        for (id, v) in [(k3, 3.), (k5, 5.)] {
            g.nodes.iter_mut().find(|n| n.id == id).unwrap().params[0] = v;
        }
        g.connect((k3, 0), (e, 4)).unwrap();
        g.connect((k5, 0), (e, 5)).unwrap();
        g.connect((e, 0), (out, 0)).unwrap();
        assert!(g.connect((k3, 0), (e, 6)).is_err(), "no seventh pin");
        g.enabled = true;
        g.validate().unwrap();
        let (o, _) = g.evaluate(&d).unwrap();
        assert_eq!(o.xyz[0][0], 11.);
        // Unconnected $ pins use the value typed next to them.
        g.links.retain(|l| l.to != (e, 5));
        g.nodes.iter_mut().find(|n| n.id == e).unwrap().defaults = vec![0., 0., 0., 0., 0., 0.5];
        assert_eq!(g.evaluate(&d).unwrap().0.xyz[0][0], 6.5);
        assert!(expr::parse("1 + $").is_err());
    }
    #[test]
    fn time_drives_rotation_through_a_reroute() {
        let d = data();
        let mut g = Graph::from_transform(&Transform::default());
        let out = g.output().unwrap().id;
        g.links.retain(|l| l.to.0 != out);
        // X = 1, Y = 0, Z = 0, rotated about Y by yaw = Time (speed 1) via a reroute knot.
        let one = g.add(Op::Constant, [0., 0.]);
        let zero = g.add(Op::Constant, [0., 40.]);
        for n in g.nodes.iter_mut().filter(|n| n.id == zero) {
            n.params[0] = 0.;
        }
        let time = g.add(Op::Time, [0., 80.]);
        let knot = g.add(Op::Reroute, [100., 80.]);
        let rot = g.add(Op::Rotate3, [200., 0.]);
        for (from, to) in [((one, 0), (rot, 0)), ((zero, 0), (rot, 1)), ((zero, 0), (rot, 2)), ((time, 0), (knot, 0)), ((knot, 0), (rot, 3)), ((rot, 0), (out, 0)), ((rot, 1), (out, 1)), ((rot, 2), (out, 2))] {
            g.connect(from, to).unwrap();
        }
        g.enabled = true;
        assert!(g.uses_time());
        for t in [0., 0.5, std::f64::consts::FRAC_PI_2] {
            set_time(t);
            let (o, _) = g.evaluate(&d).unwrap();
            // yaw about Y: (x, z) = (cos t, −sin t).
            assert!((o.xyz[0][0] - t.cos()).abs() < 1e-12 && (o.xyz[0][2] + t.sin()).abs() < 1e-12, "t={t}: {:?}", o.xyz[0]);
        }
        // Old saved Rotate3 nodes (3 inputs) still rotate by their parameters only.
        set_time(0.);
    }
    #[test]
    fn converted_classic_mapping_reproduces_transform_exactly() {
        let d = data();
        let mut t = Transform::default();
        for case in 0..4 {
            t.axes = [[0, 1, 4], [2, 3, 6], [5, 4, 0], [0, 1, 6]][case];
            t.polar = case == 1;
            t.log = case >= 2;
            t.normalize = case == 3;
            t.scale = [1., 0.5, 1. / 180.];
            t.shift = [0.1, -0.2, 0.];
            t.rotation = 0.3 * case as f64;
            let g = Graph::from_transform(&t);
            g.validate().unwrap();
            let (out, _) = g.evaluate(&d).unwrap();
            let classic = t.project(&d);
            for (a, b) in out.xyz.iter().zip(&classic) {
                for k in 0..3 {
                    assert!((a[k] - b[k]).abs() < 1e-12 || (a[k].is_nan() && b[k].is_nan()), "case {case}: {a:?} vs {b:?}");
                }
            }
        }
    }
    #[test]
    fn expressions_parse_evaluate_and_reject_bad_input() {
        let v = expr::Vars { inputs: [2., 3., 0., 0.], fields: [0.5, -1., 0., 0., 2., 0., 7., 0., 0., 0.], index: 0.25, extra: &[], globals: &[], scratch: &[] };
        let cases = [("a*b + 1", 7.), ("-a^2", -4.), ("2^3^2", 512.), ("hypot(a, b)^2", 13.), ("re + im", -0.5), ("n / 7 + i", 1.25), ("clamp(mag, 0, 1)", 1.), ("mix(a, b, 0.5)", 2.5), ("1.5e2", 150.), ("sin(pi/2)", 1.)];
        for (src, want) in cases {
            let got = expr::parse(src).unwrap().eval(&v);
            assert!((got - want).abs() < 1e-12, "{src} = {got}");
        }
        for bad in ["a +", "foo(1)", "sin(1, 2)", "(a", "a b", "zz"] {
            assert!(expr::parse(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn graphs_refuse_loops_and_evaluate_math_and_dimension_nodes() {
        let d = data();
        let mut g = Graph { enabled: true, ..Default::default() };
        let re = g.add(Op::Field, [0., 0.]);
        let im = g.add(Op::Field, [0., 80.]);
        g.nodes[1].params = vec![1.];
        let sq = g.add(Op::CPow, [150., 0.]);
        let out = g.add(Op::Output, [300., 0.]);
        g.connect((re, 0), (sq, 0)).unwrap();
        g.connect((im, 0), (sq, 1)).unwrap();
        g.connect((sq, 0), (out, 0)).unwrap();
        g.connect((sq, 1), (out, 1)).unwrap();
        assert!(g.connect((sq, 0), (sq, 0)).is_err());
        let (o, cols) = g.evaluate(&d).unwrap();
        for (p, r) in o.xyz.iter().zip(&d.rows) {
            let (x, y) = (r.fields[0], r.fields[1]);
            assert!((p[0] - (x * x - y * y)).abs() < 1e-9 && (p[1] - 2. * x * y).abs() < 1e-9);
        }
        assert_eq!(cols.len(), 4);
        // An extra dimension enters XYZ through Project N-D; disconnected extras change nothing.
        let proj = g.add(Op::ProjectNd, [200., 200.]);
        let mag = g.add(Op::Field, [0., 200.]);
        g.nodes.iter_mut().find(|n| n.id == mag).unwrap().params = vec![4.];
        g.connect((sq, 0), (proj, 0)).unwrap();
        g.connect((proj, 0), (out, 0)).unwrap();
        let (a, _) = g.evaluate(&d).unwrap();
        assert_eq!(a.xyz[5][0], o.xyz[5][0]);
        g.connect((mag, 0), (proj, 3)).unwrap();
        let (b, _) = g.evaluate(&d).unwrap();
        let w = crate::nd::Projection::default().weights[0][0];
        assert!((b.xyz[5][0] - (a.xyz[5][0] + 0.6 * w * d.rows[5].fields[4])).abs() < 1e-9);
        // Removing the output is refused; removing other nodes drops their links.
        g.remove(out);
        assert!(g.output().is_some());
        g.remove(proj);
        assert!(g.links.iter().all(|l| l.from.0 != proj && l.to.0 != proj));
        let _ = Source::Mandelbrot;
    }
}
