//! User escape-time formulas: z ← f(z, c) over the complex numbers, parsed once and compiled to
//! a small stack program so the per-pixel loop stays fast.
//!
//! Grammar: numbers, `i`, `pi`, `e`, variables `z` and `c`, `+ - * / ^` (right-associative power;
//! integer exponents use repeated squaring), unary minus, parentheses, and the functions
//! sin cos tan sinh cosh exp log sqrt abs (componentwise |re| + i|im|), conj, re, im, norm (|z|²).
use num_complex::Complex64 as C;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Const(C),
    Z,
    Cv,
    Add,
    Sub,
    Mul,
    Div,
    PowI(i32),
    Pow,
    Neg,
    F(Func),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Func {
    Sin,
    Cos,
    Tan,
    Sinh,
    Cosh,
    Exp,
    Log,
    Sqrt,
    Abs,
    Conj,
    Re,
    Im,
    Norm,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    /// One op list per hybrid stage; iteration n uses stage n mod len.
    stages: Vec<Vec<Op>>,
    depth: usize,
}
/// A ready-made formula: f(z, c), z₀ (or the constant c on Newton planes), whether the pixel
/// is the starting z (Newton plane) and whether to stop on convergence (root basins).
pub struct Preset {
    pub name: &'static str,
    pub formula: &'static str,
    pub z0: [f64; 2],
    pub pixel_z: bool,
    pub converge: bool,
}
const fn p(name: &'static str, formula: &'static str, z0: [f64; 2], pixel_z: bool, converge: bool) -> Preset {
    Preset { name, formula, z0, pixel_z, converge }
}
pub const PRESETS: [Preset; 12] = [
    p("Mandelbrot", "z^2 + c", [0., 0.], false, false),
    p("Multibrot 3", "z^3 + c", [0., 0.], false, false),
    p("Burning Ship", "abs(z)^2 + c", [0., 0.], false, false),
    p("Tricorn", "conj(z)^2 + c", [0., 0.], false, false),
    p("Celtic", "abs(re(z^2)) + i*im(z^2) + c", [0., 0.], false, false),
    p("Magnet I", "((z^2 + c - 1)/(2z + c - 2))^2", [0., 0.], false, false),
    p("Cubic Burning Ship", "abs(z)^3 + c", [0., 0.], false, false),
    p("Sine", "c*sin(z)", [std::f64::consts::FRAC_PI_2, 0.], false, false),
    p("Newton z³−1", "z - (z^3 - 1)/(3z^2)", [0., 0.], true, true),
    p("Newton z⁵−1", "z - (z^5 - 1)/(5z^4)", [0., 0.], true, true),
    p("Nova", "z - (z^3 - 1)/(3z^2) + c", [1., 0.], false, true),
    p("Hybrid Ship", "z^2 + c; abs(z)^2 + c", [0., 0.], false, false),
];

struct Parser<'a> {
    s: &'a [u8],
    p: usize,
    out: Vec<Op>,
}
impl Parser<'_> {
    fn ws(&mut self) {
        while self.p < self.s.len() && self.s[self.p].is_ascii_whitespace() {
            self.p += 1;
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.s.get(self.p).copied()
    }
    fn expr(&mut self) -> Result<(), String> {
        self.term()?;
        while let Some(b) = self.peek() {
            match b {
                b'+' | b'-' => {
                    self.p += 1;
                    self.term()?;
                    self.out.push(if b == b'+' { Op::Add } else { Op::Sub });
                }
                _ => break,
            }
        }
        Ok(())
    }
    fn term(&mut self) -> Result<(), String> {
        self.unary()?;
        while let Some(b) = self.peek() {
            match b {
                b'*' | b'/' => {
                    self.p += 1;
                    self.unary()?;
                    self.out.push(if b == b'*' { Op::Mul } else { Op::Div });
                }
                // Implicit multiplication: "2z", "2(z+1)", "2i".
                b'(' | b'a'..=b'z' => {
                    self.unary()?;
                    self.out.push(Op::Mul);
                }
                _ => break,
            }
        }
        Ok(())
    }
    fn unary(&mut self) -> Result<(), String> {
        if self.peek() == Some(b'-') {
            self.p += 1;
            self.unary()?;
            self.out.push(Op::Neg);
            return Ok(());
        }
        if self.peek() == Some(b'+') {
            self.p += 1;
        }
        self.power()
    }
    fn power(&mut self) -> Result<(), String> {
        self.atom()?;
        if self.peek() == Some(b'^') {
            self.p += 1;
            let start = self.out.len();
            self.unary()?;
            // Constant integer exponents compile to repeated squaring.
            if self.out.len() == start + 1 {
                if let Op::Const(k) = self.out[start] {
                    if k.im == 0. && k.re.fract() == 0. && k.re.abs() <= 64. {
                        self.out.truncate(start);
                        self.out.push(Op::PowI(k.re as i32));
                        return Ok(());
                    }
                }
            }
            self.out.push(Op::Pow);
        }
        Ok(())
    }
    fn atom(&mut self) -> Result<(), String> {
        match self.peek() {
            Some(b'(') => {
                self.p += 1;
                self.expr()?;
                if self.peek() != Some(b')') {
                    return Err("Missing ')'".into());
                }
                self.p += 1;
                Ok(())
            }
            Some(b) if b.is_ascii_digit() || b == b'.' => {
                let start = self.p;
                while self.p < self.s.len() && (self.s[self.p].is_ascii_digit() || self.s[self.p] == b'.') {
                    self.p += 1;
                }
                if self.p < self.s.len() && (self.s[self.p] == b'e' || self.s[self.p] == b'E') && self.s.get(self.p + 1).is_some_and(|d| d.is_ascii_digit() || *d == b'-' || *d == b'+') {
                    self.p += 2;
                    while self.p < self.s.len() && self.s[self.p].is_ascii_digit() {
                        self.p += 1;
                    }
                }
                let text = std::str::from_utf8(&self.s[start..self.p]).unwrap();
                let v: f64 = text.parse().map_err(|_| format!("Invalid number '{text}'"))?;
                self.out.push(Op::Const(C::new(v, 0.)));
                Ok(())
            }
            Some(b) if b.is_ascii_alphabetic() => {
                let start = self.p;
                while self.p < self.s.len() && self.s[self.p].is_ascii_alphanumeric() {
                    self.p += 1;
                }
                let name = std::str::from_utf8(&self.s[start..self.p]).unwrap().to_ascii_lowercase();
                let func = match name.as_str() {
                    "z" => return Ok(self.out.push(Op::Z)),
                    "c" => return Ok(self.out.push(Op::Cv)),
                    "i" => return Ok(self.out.push(Op::Const(C::new(0., 1.)))),
                    "pi" => return Ok(self.out.push(Op::Const(C::new(std::f64::consts::PI, 0.)))),
                    "e" => return Ok(self.out.push(Op::Const(C::new(std::f64::consts::E, 0.)))),
                    "sin" => Func::Sin,
                    "cos" => Func::Cos,
                    "tan" => Func::Tan,
                    "sinh" => Func::Sinh,
                    "cosh" => Func::Cosh,
                    "exp" => Func::Exp,
                    "log" | "ln" => Func::Log,
                    "sqrt" => Func::Sqrt,
                    "abs" => Func::Abs,
                    "conj" => Func::Conj,
                    "re" | "real" => Func::Re,
                    "im" | "imag" => Func::Im,
                    "norm" => Func::Norm,
                    _ => return Err(format!("Unknown name '{name}' (use z, c, i, pi, e or a function)")),
                };
                if self.peek() != Some(b'(') {
                    return Err(format!("'{name}' needs parentheses"));
                }
                self.p += 1;
                self.expr()?;
                if self.peek() != Some(b')') {
                    return Err("Missing ')'".into());
                }
                self.p += 1;
                self.out.push(Op::F(func));
                Ok(())
            }
            Some(b) => Err(format!("Unexpected '{}'", b as char)),
            None => Err("Unexpected end of formula".into()),
        }
    }
}
impl Program {
    /// Parse a formula, or a hybrid of several separated by ';' that alternate per iteration
    /// (e.g. "z^2 + c; abs(z)^2 + c").
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > 400 {
            return Err("Formula must be at most 400 characters".into());
        }
        let parts: Vec<&str> = text.split(';').map(str::trim).filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            return Err("Empty formula".into());
        }
        if parts.len() > 8 {
            return Err("A hybrid can alternate at most 8 formulas".into());
        }
        let (mut stages, mut depth) = (vec![], 0);
        for part in parts {
            let (ops, d) = Self::parse_one(part).map_err(|e| if text.contains(';') { format!("In '{part}': {e}") } else { e })?;
            stages.push(ops);
            depth = depth.max(d);
        }
        Ok(Self { stages, depth })
    }
    fn parse_one(text: &str) -> Result<(Vec<Op>, usize), String> {
        let mut p = Parser { s: text.as_bytes(), p: 0, out: vec![] };
        p.expr()?;
        if p.peek().is_some() {
            return Err(format!("Unexpected '{}' in formula", p.s[p.p] as char));
        }
        // Stack depth check (also validates the program).
        let (mut d, mut depth) = (0i64, 0i64);
        for op in &p.out {
            d += match op {
                Op::Const(_) | Op::Z | Op::Cv => 1,
                Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Pow => -1,
                _ => 0,
            };
            depth = depth.max(d);
        }
        if d != 1 {
            return Err("Malformed formula".into());
        }
        Ok((p.out, depth as usize))
    }
    /// True when every operation is complex-differentiable (no abs, conj, re, im, norm), so
    /// steps are complex-linear in δz and BLA applies.
    pub fn holomorphic(&self) -> bool {
        self.stages.iter().flatten().all(|op| !matches!(op, Op::F(Func::Abs | Func::Conj | Func::Re | Func::Im | Func::Norm)))
    }
    /// Smallest |component| among the arguments of abs() at this point: abs is linear in δ only
    /// while no component changes sign (∞ when the formula has no abs).
    pub fn abs_margin(&self, n: usize, z: C, c: C) -> f64 {
        let ops = if self.stages.len() == 1 { &self.stages[0] } else { &self.stages[n % self.stages.len()] };
        if !ops.contains(&Op::F(Func::Abs)) {
            return f64::INFINITY;
        }
        let mut stack: Vec<C> = Vec::with_capacity(8);
        let mut margin = f64::INFINITY;
        let mut prev: Option<Op> = None;
        for op in ops {
            if let Op::F(Func::Abs) = op {
                let a = *stack.last().unwrap();
                // re(…)/im(…) results are real: their imaginary part (value and delta) is
                // identically zero, so only the real component can change sign.
                let real_only = matches!(prev, Some(Op::F(Func::Re | Func::Im | Func::Norm)));
                margin = margin.min(a.re.abs());
                if !real_only {
                    margin = margin.min(a.im.abs());
                }
            }
            prev = Some(*op);
            // Re-evaluate this op on the value stack (same semantics as eval_at).
            match *op {
                Op::Const(k) => stack.push(k),
                Op::Z => stack.push(z),
                Op::Cv => stack.push(c),
                Op::Neg => {
                    let a = stack.last_mut().unwrap();
                    *a = -*a;
                }
                Op::PowI(k) => {
                    let a = stack.last_mut().unwrap();
                    *a = powi(*a, k);
                }
                Op::F(_) => {
                    let single = Program { stages: vec![vec![Op::Z, *op]], depth: 2 };
                    let a = stack.last_mut().unwrap();
                    *a = single.eval(*a, c, &mut vec![]);
                }
                _ => {
                    let b = stack.pop().unwrap();
                    let a = stack.last_mut().unwrap();
                    *a = match *op {
                        Op::Add => *a + b,
                        Op::Sub => *a - b,
                        Op::Mul => *a * b,
                        Op::Div => *a / b,
                        _ => a.powc(b),
                    };
                }
            }
        }
        margin
    }
    /// The op list for iteration `n` (its hybrid stage).
    pub fn ops_at(&self, n: usize) -> &[Op] {
        if self.stages.len() == 1 { &self.stages[0] } else { &self.stages[n % self.stages.len()] }
    }
    /// WGSL source for `fn formula(z: vec2<f32>, c: vec2<f32>, n: u32) -> vec2<f32>` (complex
    /// helpers come from the GPU shader prelude). Hybrid stages switch on n mod stages.
    pub fn to_wgsl(&self) -> String {
        let lit = |x: f64| {
            let x = if x.is_finite() { x as f32 } else { 0. };
            format!("{:e}", x)
        };
        let mut out = String::from("fn formula(z: vec2<f32>, c: vec2<f32>, n: u32) -> vec2<f32> {\n");
        for (k, ops) in self.stages.iter().enumerate() {
            out += &format!("    if (n % {}u == {}u) {{\n", self.stages.len(), k);
            let mut stack: Vec<String> = vec![];
            let mut tmp = 0usize;
            let mut push = |expr: String, stack: &mut Vec<String>, out: &mut String| {
                let name = format!("t{k}_{tmp}");
                tmp += 1;
                *out += &format!("        let {name} = {expr};\n");
                stack.push(name);
            };
            for op in ops {
                match *op {
                    Op::Const(v) => push(format!("vec2<f32>({}, {})", lit(v.re), lit(v.im)), &mut stack, &mut out),
                    Op::Z => push("z".into(), &mut stack, &mut out),
                    Op::Cv => push("c".into(), &mut stack, &mut out),
                    Op::Neg => {
                        let a = stack.pop().unwrap();
                        push(format!("-{a}"), &mut stack, &mut out);
                    }
                    Op::PowI(e) => {
                        let a = stack.pop().unwrap();
                        push(format!("cpowi({a}, {e})"), &mut stack, &mut out);
                    }
                    Op::F(f) => {
                        let a = stack.pop().unwrap();
                        let name = match f {
                            Func::Sin => "csin",
                            Func::Cos => "ccos",
                            Func::Tan => "ctan",
                            Func::Sinh => "csinh",
                            Func::Cosh => "ccosh",
                            Func::Exp => "cexp",
                            Func::Log => "clog",
                            Func::Sqrt => "csqrt",
                            Func::Abs => "cabsc",
                            Func::Conj => "conj",
                            Func::Re => "cre",
                            Func::Im => "cim",
                            Func::Norm => "cnorm",
                        };
                        push(format!("{name}({a})"), &mut stack, &mut out);
                    }
                    _ => {
                        let b = stack.pop().unwrap();
                        let a = stack.pop().unwrap();
                        let e = match *op {
                            Op::Add => format!("{a} + {b}"),
                            Op::Sub => format!("{a} - {b}"),
                            Op::Mul => format!("cmul({a}, {b})"),
                            Op::Div => format!("cdiv({a}, {b})"),
                            _ => format!("cpow({a}, {b})"),
                        };
                        push(e, &mut stack, &mut out);
                    }
                }
            }
            out += &format!("        return {};\n    }}\n", stack.pop().unwrap());
        }
        out += "    return z;\n}\n";
        out
    }
    /// Number of hybrid stages (1 for an ordinary formula).
    pub fn stage_count(&self) -> usize {
        self.stages.len()
    }
    pub fn stack(&self) -> Vec<C> {
        Vec::with_capacity(self.depth)
    }
    /// Evaluate f(z, c). `stack` is scratch space from `stack()`.
    #[inline]
    pub fn eval(&self, z: C, c: C, stack: &mut Vec<C>) -> C {
        self.eval_at(0, z, c, stack)
    }
    /// Evaluate the hybrid stage for iteration `n`.
    #[inline]
    pub fn eval_at(&self, n: usize, z: C, c: C, stack: &mut Vec<C>) -> C {
        stack.clear();
        let ops = if self.stages.len() == 1 { &self.stages[0] } else { &self.stages[n % self.stages.len()] };
        for op in ops {
            match *op {
                Op::Const(k) => stack.push(k),
                Op::Z => stack.push(z),
                Op::Cv => stack.push(c),
                Op::Neg => {
                    let a = stack.last_mut().unwrap();
                    *a = -*a;
                }
                Op::PowI(k) => {
                    let a = stack.last_mut().unwrap();
                    *a = powi(*a, k);
                }
                Op::F(f) => {
                    let a = stack.last_mut().unwrap();
                    *a = match f {
                        Func::Sin => a.sin(),
                        Func::Cos => a.cos(),
                        Func::Tan => a.tan(),
                        Func::Sinh => a.sinh(),
                        Func::Cosh => a.cosh(),
                        Func::Exp => a.exp(),
                        Func::Log => a.ln(),
                        Func::Sqrt => a.sqrt(),
                        Func::Abs => C::new(a.re.abs(), a.im.abs()),
                        Func::Conj => a.conj(),
                        Func::Re => C::new(a.re, 0.),
                        Func::Im => C::new(a.im, 0.),
                        Func::Norm => C::new(a.norm_sqr(), 0.),
                    };
                }
                _ => {
                    let b = stack.pop().unwrap();
                    let a = stack.last_mut().unwrap();
                    *a = match *op {
                        Op::Add => *a + b,
                        Op::Sub => *a - b,
                        Op::Mul => *a * b,
                        Op::Div => *a / b,
                        _ => a.powc(b),
                    };
                }
            }
        }
        stack[0]
    }
}
/// A value with its partial derivatives ∂/∂z and ∂/∂c (forward-mode differentiation).
#[derive(Clone, Copy, Debug)]
pub struct Dual {
    pub v: C,
    pub dz: C,
    pub dc: C,
}
impl Dual {
    fn map(self, v: C, d: C) -> Dual {
        // Chain rule for a holomorphic function with derivative d.
        Dual { v, dz: self.dz * d, dc: self.dc * d }
    }
    fn lin(self, v: C, f: impl Fn(C) -> C) -> Dual {
        // A real-linear (non-holomorphic) map applied to the derivatives too.
        Dual { v, dz: f(self.dz), dc: f(self.dc) }
    }
}
impl Program {
    /// Evaluate f(z, c) with ∂f/∂z and ∂f/∂c for iteration `n`'s hybrid stage. Non-holomorphic
    /// functions (abs, conj, re, im, norm) apply their real-linear derivative componentwise,
    /// which is what slope lighting and distance estimates need from them.
    pub fn eval_dual(&self, n: usize, z: C, c: C, stack: &mut Vec<Dual>) -> Dual {
        self.eval_seeded(n, z, c, C::new(1., 0.), C::new(1., 0.), stack)
    }
    /// As `eval_dual` with the derivative directions seeded: `dz` of the result is the
    /// directional derivative along `sz` in z, `dc` along `sc` in c. With seeds 1 and i this
    /// gives the real Jacobian columns of non-holomorphic formulas.
    pub fn eval_seeded(&self, n: usize, z: C, c: C, sz: C, sc: C, stack: &mut Vec<Dual>) -> Dual {
        let zero = C::new(0., 0.);
        let one = C::new(1., 0.);
        stack.clear();
        let ops = if self.stages.len() == 1 { &self.stages[0] } else { &self.stages[n % self.stages.len()] };
        for op in ops {
            match *op {
                Op::Const(k) => stack.push(Dual { v: k, dz: zero, dc: zero }),
                Op::Z => stack.push(Dual { v: z, dz: sz, dc: zero }),
                Op::Cv => stack.push(Dual { v: c, dz: zero, dc: sc }),
                Op::Neg => {
                    let a = stack.last_mut().unwrap();
                    *a = Dual { v: -a.v, dz: -a.dz, dc: -a.dc };
                }
                Op::PowI(k) => {
                    let a = stack.last_mut().unwrap();
                    let d = if k == 0 { zero } else { powi(a.v, k - 1) * k as f64 };
                    *a = a.map(powi(a.v, k), d);
                }
                Op::F(f) => {
                    let a = stack.last_mut().unwrap();
                    let x = a.v;
                    *a = match f {
                        Func::Sin => a.map(x.sin(), x.cos()),
                        Func::Cos => a.map(x.cos(), -x.sin()),
                        Func::Tan => a.map(x.tan(), one / (x.cos() * x.cos())),
                        Func::Sinh => a.map(x.sinh(), x.cosh()),
                        Func::Cosh => a.map(x.cosh(), x.sinh()),
                        Func::Exp => a.map(x.exp(), x.exp()),
                        Func::Log => a.map(x.ln(), one / x),
                        Func::Sqrt => a.map(x.sqrt(), one / (2. * x.sqrt())),
                        Func::Abs => {
                            let (sr, si) = (x.re.signum(), x.im.signum());
                            a.lin(C::new(x.re.abs(), x.im.abs()), |d| C::new(sr * d.re, si * d.im))
                        }
                        Func::Conj => a.lin(x.conj(), |d| d.conj()),
                        Func::Re => a.lin(C::new(x.re, 0.), |d| C::new(d.re, 0.)),
                        Func::Im => a.lin(C::new(x.im, 0.), |d| C::new(d.im, 0.)),
                        Func::Norm => a.lin(C::new(x.norm_sqr(), 0.), |d| C::new(2. * (x.re * d.re + x.im * d.im), 0.)),
                    };
                }
                _ => {
                    let b = stack.pop().unwrap();
                    let a = stack.last_mut().unwrap();
                    *a = match *op {
                        Op::Add => Dual { v: a.v + b.v, dz: a.dz + b.dz, dc: a.dc + b.dc },
                        Op::Sub => Dual { v: a.v - b.v, dz: a.dz - b.dz, dc: a.dc - b.dc },
                        Op::Mul => Dual { v: a.v * b.v, dz: a.dz * b.v + a.v * b.dz, dc: a.dc * b.v + a.v * b.dc },
                        Op::Div => {
                            let b2 = b.v * b.v;
                            Dual { v: a.v / b.v, dz: (a.dz * b.v - a.v * b.dz) / b2, dc: (a.dc * b.v - a.v * b.dc) / b2 }
                        }
                        _ => {
                            // a^b = exp(b ln a): d = a^b (b′ ln a + b a′/a).
                            let v = a.v.powc(b.v);
                            let ln = a.v.ln();
                            Dual { v, dz: v * (b.dz * ln + b.v * a.dz / a.v), dc: v * (b.dc * ln + b.v * a.dc / a.v) }
                        }
                    };
                }
            }
        }
        stack[0]
    }
}
/// e^x − 1 without cancellation for small x.
fn expm1(x: C) -> C {
    if x.norm() < 1e-3 {
        let mut term = x;
        let mut sum = x;
        for k in 2..10 {
            term = term * x / k as f64;
            sum += term;
        }
        sum
    } else {
        x.exp() - 1.
    }
}
/// ln(1 + x) without cancellation for small x.
fn log1p(x: C) -> C {
    if x.norm() < 1e-3 {
        let mut power = x;
        let mut sum = x;
        for k in 2..12 {
            power = power * -x;
            sum += power / k as f64;
        }
        sum
    } else {
        (x + 1.).ln()
    }
}
/// As `iterate`, also tracking the derivative of z with respect to the plane coordinate:
/// dz/dc for Mandelbrot-style planes (`pixel_is_c`), dz/dz₀ otherwise. Returns
/// (iterations, |z|² or |Δz|², state, z, derivative).
#[allow(clippy::too_many_arguments)]
pub fn iterate_d(program: &Program, z0: C, c: C, pixel_is_c: bool, limit: usize, bailout: f64, converge: f64, stack: &mut Vec<Dual>) -> (usize, f64, State, C, C) {
    let b2 = bailout * bailout;
    let (mut z, mut der) = (z0, if pixel_is_c { C::new(0., 0.) } else { C::new(1., 0.) });
    for n in 0..limit {
        let r = z.norm_sqr();
        if r > b2 || !r.is_finite() {
            return (n, if r.is_finite() { r } else { b2 * b2 }, State::Escaped, z, der);
        }
        let d = program.eval_dual(n, z, c, stack);
        let next_der = d.dz * der + if pixel_is_c { d.dc } else { C::new(0., 0.) };
        if converge > 0. {
            let dd = (d.v - z).norm_sqr();
            if dd < converge {
                return (n, dd, State::Converged, d.v, next_der);
            }
        }
        z = d.v;
        der = next_der;
    }
    (limit, z.norm_sqr(), State::Bounded, z, der)
}
/// Complex double-double (~32 significant digits) for deeper custom-formula zooms.
#[derive(Clone, Copy, Debug)]
pub struct Cd {
    pub re: Dd,
    pub im: Dd,
}
use crate::dd::Dd;
impl Cd {
    pub fn new(re: Dd, im: Dd) -> Self {
        Self { re, im }
    }
    fn from_c(c: C) -> Self {
        Self { re: Dd::from(c.re), im: Dd::from(c.im) }
    }
    fn add(self, o: Cd) -> Cd {
        Cd::new(self.re + o.re, self.im + o.im)
    }
    fn sub(self, o: Cd) -> Cd {
        Cd::new(self.re - o.re, self.im - o.im)
    }
    fn mul(self, o: Cd) -> Cd {
        Cd::new(self.re * o.re - self.im * o.im, self.re * o.im + self.im * o.re)
    }
    fn div(self, o: Cd) -> Cd {
        let d = o.re * o.re + o.im * o.im;
        Cd::new((self.re * o.re + self.im * o.im) / d, (self.im * o.re - self.re * o.im) / d)
    }
    fn neg(self) -> Cd {
        Cd::new(-self.re, -self.im)
    }
    pub fn norm_sqr(self) -> f64 {
        (self.re * self.re + self.im * self.im).value()
    }
    pub fn to_c(self) -> C {
        C::new(self.re.value(), self.im.value())
    }
}
fn dd_abs(x: Dd) -> Dd {
    if x.value() < 0. { -x } else { x }
}
fn powi_cd(mut a: Cd, k: i32) -> Cd {
    let neg = k < 0;
    let mut n = k.unsigned_abs();
    let one = Cd::from_c(C::new(1., 0.));
    let mut r = one;
    while n > 0 {
        if n & 1 == 1 {
            r = r.mul(a);
        }
        a = a.mul(a);
        n >>= 1;
    }
    if neg { one.div(r) } else { r }
}
impl Program {
    /// True when every operation has an exact double-double form (arithmetic, integer powers,
    /// abs, conj, re, im, norm). Transcendental functions and general powers stay f64.
    pub fn dd_capable(&self) -> bool {
        self.stages.iter().flatten().all(|op| !matches!(op, Op::Pow | Op::F(Func::Sin | Func::Cos | Func::Tan | Func::Sinh | Func::Cosh | Func::Exp | Func::Log | Func::Sqrt)))
    }
    /// Evaluate in complex double-double (only for `dd_capable` programs).
    pub fn eval_dd(&self, n: usize, z: Cd, c: Cd, stack: &mut Vec<Cd>) -> Cd {
        stack.clear();
        let ops = if self.stages.len() == 1 { &self.stages[0] } else { &self.stages[n % self.stages.len()] };
        for op in ops {
            match *op {
                Op::Const(k) => stack.push(Cd::from_c(k)),
                Op::Z => stack.push(z),
                Op::Cv => stack.push(c),
                Op::Neg => {
                    let a = stack.last_mut().unwrap();
                    *a = a.neg();
                }
                Op::PowI(k) => {
                    let a = stack.last_mut().unwrap();
                    *a = powi_cd(*a, k);
                }
                Op::F(f) => {
                    let a = stack.last_mut().unwrap();
                    let zero = Dd::from(0.);
                    *a = match f {
                        Func::Abs => Cd::new(dd_abs(a.re), dd_abs(a.im)),
                        Func::Conj => Cd::new(a.re, -a.im),
                        Func::Re => Cd::new(a.re, zero),
                        Func::Im => Cd::new(a.im, zero),
                        Func::Norm => Cd::new(a.re * a.re + a.im * a.im, zero),
                        // Not reachable for dd_capable programs; keep f64 behaviour.
                        _ => Cd::from_c(self.eval_at(n, a.to_c(), c.to_c(), &mut vec![])),
                    };
                }
                _ => {
                    let b = stack.pop().unwrap();
                    let a = stack.last_mut().unwrap();
                    *a = match *op {
                        Op::Add => a.add(b),
                        Op::Sub => a.sub(b),
                        Op::Mul => a.mul(b),
                        Op::Div => a.div(b),
                        _ => Cd::from_c(a.to_c().powc(b.to_c())),
                    };
                }
            }
        }
        stack[0]
    }
}
impl Program {
    /// Formulas with an exact perturbation form (arithmetic, integer powers, abs, conj, re,
    /// im, norm): eligible for perturbation deep zoom.
    pub fn perturb_capable(&self) -> bool {
        // Every operation has an exact delta rule and an arbitrary-precision reference form.
        true
    }
    /// Evaluate in arbitrary precision (reference orbits). `n` limbs; values as (re, im).
    pub fn eval_big(&self, it: usize, z: &(Big, Big), c: &(Big, Big), n: usize) -> (Big, Big) {
        let mut stack: Vec<(Big, Big)> = Vec::with_capacity(8);
        let ops = if self.stages.len() == 1 { &self.stages[0] } else { &self.stages[it % self.stages.len()] };
        let mul = |a: &(Big, Big), b: &(Big, Big)| (a.0.mul(&b.0, n).sub(&a.1.mul(&b.1, n), n), a.0.mul(&b.1, n).add(&a.1.mul(&b.0, n), n));
        for op in ops {
            match *op {
                Op::Const(k) => stack.push((Big::from_f64(k.re, n), Big::from_f64(k.im, n))),
                Op::Z => stack.push(z.clone()),
                Op::Cv => stack.push(c.clone()),
                Op::Neg => {
                    let a = stack.pop().unwrap();
                    stack.push((a.0.neg(), a.1.neg()));
                }
                Op::PowI(k) => {
                    let a = stack.pop().unwrap();
                    let mut r = (Big::from_f64(1., n), Big::zero());
                    let mut base = a;
                    let mut e = k.unsigned_abs();
                    while e > 0 {
                        if e & 1 == 1 {
                            r = mul(&r, &base);
                        }
                        base = mul(&base, &base);
                        e >>= 1;
                    }
                    if k < 0 {
                        let d = r.0.mul(&r.0, n).add(&r.1.mul(&r.1, n), n).recip(n);
                        r = (r.0.mul(&d, n), r.1.neg().mul(&d, n));
                    }
                    stack.push(r);
                }
                Op::F(f) => {
                    let a = stack.pop().unwrap();
                    stack.push(match f {
                        Func::Abs => (a.0.abs(), a.1.abs()),
                        Func::Conj => (a.0, a.1.neg()),
                        Func::Re => (a.0, Big::zero()),
                        Func::Im => (a.1, Big::zero()),
                        Func::Norm => (a.0.mul(&a.0, n).add(&a.1.mul(&a.1, n), n), Big::zero()),
                        Func::Sin => crate::bigfn::csin(&a, n),
                        Func::Cos => crate::bigfn::ccos(&a, n),
                        Func::Tan => crate::bigfn::ctan(&a, n),
                        Func::Sinh => crate::bigfn::csinh(&a, n),
                        Func::Cosh => crate::bigfn::ccosh(&a, n),
                        Func::Exp => crate::bigfn::cexp(&a, n),
                        Func::Log => crate::bigfn::clog(&a, n),
                        Func::Sqrt => crate::bigfn::csqrt(&a, n),
                    });
                }
                _ => {
                    let b = stack.pop().unwrap();
                    let a = stack.pop().unwrap();
                    stack.push(match *op {
                        Op::Add => (a.0.add(&b.0, n), a.1.add(&b.1, n)),
                        Op::Sub => (a.0.sub(&b.0, n), a.1.sub(&b.1, n)),
                        Op::Mul => mul(&a, &b),
                        Op::Div => {
                            let d = b.0.mul(&b.0, n).add(&b.1.mul(&b.1, n), n).recip(n);
                            let num = mul(&a, &(b.0.clone(), b.1.clone().neg()));
                            (num.0.mul(&d, n), num.1.mul(&d, n))
                        }
                        _ => crate::bigfn::cpow(&a, &b, n),
                    });
                }
            }
        }
        stack.pop().unwrap()
    }
    /// Perturbation step: with reference values Z, C (f64) and deltas δz, δc, return
    /// δ(f) = f(Z + δz, C + δc) − f(Z, C) computed without cancellation, op by op.
    pub fn eval_pert(&self, it: usize, z: C, c: C, dz: C, dc: C, stack: &mut Vec<(C, C)>) -> C {
        stack.clear();
        let ops = if self.stages.len() == 1 { &self.stages[0] } else { &self.stages[it % self.stages.len()] };
        let zero = C::new(0., 0.);
        for op in ops {
            match *op {
                Op::Const(k) => stack.push((k, zero)),
                Op::Z => stack.push((z, dz)),
                Op::Cv => stack.push((c, dc)),
                Op::Neg => {
                    let a = stack.last_mut().unwrap();
                    *a = (-a.0, -a.1);
                }
                Op::PowI(k) => {
                    let a = stack.pop().unwrap();
                    // Repeated products with the δ product rule.
                    let mut r = (C::new(1., 0.), zero);
                    let mut base = a;
                    let mut e = k.unsigned_abs();
                    while e > 0 {
                        if e & 1 == 1 {
                            r = (r.0 * base.0, r.0 * base.1 + base.0 * r.1 + r.1 * base.1);
                        }
                        base = (base.0 * base.0, base.1 * (2. * base.0 + base.1));
                        e >>= 1;
                    }
                    if k < 0 {
                        // δ(1/R) = −δR / (R (R + δR)).
                        r = (C::new(1., 0.) / r.0, -r.1 / (r.0 * (r.0 + r.1)));
                    }
                    stack.push(r);
                }
                Op::F(f) => {
                    let (a, d) = stack.pop().unwrap();
                    stack.push(match f {
                        Func::Abs => {
                            // Componentwise |A + δ| − |A|: exact sign flip handling.
                            let comp = |x: f64, dx: f64| if (x + dx) * x >= 0. { x.signum() * dx } else { (x + dx).abs() - x.abs() };
                            let comp = |x: f64, dx: f64| if x == 0. { dx.abs() } else { comp(x, dx) };
                            (C::new(a.re.abs(), a.im.abs()), C::new(comp(a.re, d.re), comp(a.im, d.im)))
                        }
                        Func::Conj => (a.conj(), d.conj()),
                        Func::Re => (C::new(a.re, 0.), C::new(d.re, 0.)),
                        Func::Im => (C::new(a.im, 0.), C::new(d.im, 0.)),
                        Func::Norm => (C::new(a.norm_sqr(), 0.), C::new(2. * (a.re * d.re + a.im * d.im) + d.norm_sqr(), 0.)),
                        // Difference identities avoid cancellation for tiny δ.
                        Func::Sin => (a.sin(), 2. * (a + d * 0.5).cos() * (d * 0.5).sin()),
                        Func::Cos => (a.cos(), -2. * (a + d * 0.5).sin() * (d * 0.5).sin()),
                        Func::Tan => (a.tan(), d.sin() / (a.cos() * (a + d).cos())),
                        Func::Sinh => (a.sinh(), 2. * (a + d * 0.5).cosh() * (d * 0.5).sinh()),
                        Func::Cosh => (a.cosh(), 2. * (a + d * 0.5).sinh() * (d * 0.5).sinh()),
                        Func::Exp => (a.exp(), a.exp() * expm1(d)),
                        Func::Log => (a.ln(), log1p(d / a)),
                        Func::Sqrt => (a.sqrt(), d / ((a + d).sqrt() + a.sqrt())),
                    });
                }
                _ => {
                    let (b, db) = stack.pop().unwrap();
                    let (a, da) = stack.pop().unwrap();
                    stack.push(match *op {
                        Op::Add => (a + b, da + db),
                        Op::Sub => (a - b, da - db),
                        Op::Mul => (a * b, a * db + b * da + da * db),
                        Op::Div => (a / b, (da * b - a * db) / (b * (b + db))),
                        _ => {
                            // a^b = exp(b ln a): Δ(b ln a) = b·log1p(δa/a) + δb·ln(a + δa).
                            let v = a.powc(b);
                            let dl = log1p(da / a);
                            (v, v * expm1(b * dl + db * (a.ln() + dl)))
                        }
                    });
                }
            }
        }
        stack[0].1
    }
}
use crate::big::Big;
/// As `iterate`, in double-double. Returns (iterations, |z|² or |Δz|², state, z as f64).
#[allow(clippy::too_many_arguments)]
pub fn iterate_dd(program: &Program, z0: Cd, c: Cd, limit: usize, bailout: f64, converge: f64, stack: &mut Vec<Cd>) -> (usize, f64, State, C) {
    let b2 = bailout * bailout;
    let mut z = z0;
    for n in 0..limit {
        let r = z.norm_sqr();
        if r > b2 || !r.is_finite() {
            return (n, if r.is_finite() { r } else { b2 * b2 }, State::Escaped, z.to_c());
        }
        let next = program.eval_dd(n, z, c, stack);
        if converge > 0. {
            let d = next.sub(z).norm_sqr();
            if d < converge {
                return (n, d, State::Converged, next.to_c());
            }
        }
        z = next;
    }
    (limit, z.norm_sqr(), State::Bounded, z.to_c())
}
fn powi(mut a: C, k: i32) -> C {
    let neg = k < 0;
    let mut n = k.unsigned_abs();
    let mut r = C::new(1., 0.);
    while n > 0 {
        if n & 1 == 1 {
            r *= a;
        }
        a *= a;
        n >>= 1;
    }
    if neg { C::new(1., 0.) / r } else { r }
}
/// How an orbit ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Escaped,
    /// |zₙ₊₁ − zₙ|² fell below the convergence threshold (Newton/Nova basins).
    Converged,
    /// Neither within the iteration limit.
    Bounded,
}
/// Iterate a formula from z₀ (c fixed) until |z| > bailout, |Δz|² < `converge` (when > 0) or
/// `limit`. Returns (iterations, |z|² — or |Δz|² when converged, state, z).
#[inline]
pub fn iterate(program: &Program, z0: C, c: C, limit: usize, bailout: f64, converge: f64, stack: &mut Vec<C>) -> (usize, f64, State, C) {
    let b2 = bailout * bailout;
    let mut z = z0;
    for n in 0..limit {
        let r = z.norm_sqr();
        if r > b2 || !r.is_finite() {
            return (n, if r.is_finite() { r } else { b2 * b2 }, State::Escaped, z);
        }
        let next = program.eval_at(n, z, c, stack);
        if converge > 0. {
            let d = (next - z).norm_sqr();
            if d < converge {
                return (n, d, State::Converged, next);
            }
        }
        z = next;
    }
    (limit, z.norm_sqr(), State::Bounded, z)
}
/// Escape-only iteration: (iterations, |z|², escaped, z).
#[inline]
pub fn escape(program: &Program, z0: C, c: C, limit: usize, bailout: f64, stack: &mut Vec<C>) -> (usize, f64, bool, C) {
    let (n, r, s, z) = iterate(program, z0, c, limit, bailout, 0., stack);
    (n, r, s == State::Escaped, z)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_and_evaluates_complex_formulas() {
        let mut s = vec![];
        let z = C::new(0.3, -0.7);
        let c = C::new(-0.4, 0.2);
        let check = |f: &str, want: C, s: &mut Vec<C>| {
            let p = Program::parse(f).unwrap_or_else(|e| panic!("{f}: {e}"));
            let got = p.eval(z, c, s);
            assert!((got - want).norm() < 1e-12, "{f}: {got} vs {want}");
        };
        check("z^2 + c", z * z + c, &mut s);
        check("z^3+c", z * z * z + c, &mut s);
        check("abs(z)^2 + c", C::new(0.3, 0.7).powi(2) + c, &mut s);
        check("conj(z)^2 + c", z.conj() * z.conj() + c, &mut s);
        check("2z - 3i*c", 2. * z - C::new(0., 3.) * c, &mut s);
        check("-z^2", -(z * z), &mut s);
        check("2^3^2", C::new(512., 0.), &mut s);
        check("z^-1", 1. / z, &mut s);
        check("exp(i*pi) + 1", C::new(0., 0.), &mut s);
        check("re(z) + im(z)*i + norm(c)", z + c.norm_sqr(), &mut s);
        check("z^0.5", z.powc(C::new(0.5, 0.)), &mut s);
        // Derivatives: compare with central differences for holomorphic formulas.
        for f in ["z^2 + c", "z^3 + c*z", "c*sin(z)", "(z^2 + c - 1)/(2z + c - 2)", "exp(z) + c", "z^0.5 + c"] {
            let p = Program::parse(f).unwrap();
            let mut ds = vec![];
            let d = p.eval_dual(0, z, c, &mut ds);
            let h = 1e-6;
            let fz = (p.eval(z + h, c, &mut s) - p.eval(z - h, c, &mut s)) / (2. * h);
            let fc = (p.eval(z, c + h, &mut s) - p.eval(z, c - h, &mut s)) / (2. * h);
            assert!((d.v - p.eval(z, c, &mut s)).norm() < 1e-12, "{f}");
            assert!((d.dz - fz).norm() < 1e-6 * fz.norm().max(1.), "{f}: ∂z {} vs {}", d.dz, fz);
            assert!((d.dc - fc).norm() < 1e-6 * fc.norm().max(1.), "{f}: ∂c {} vs {}", d.dc, fc);
        }
        // Double-double agrees with f64 on dd-capable formulas, and capability is detected.
        for f in ["z^2 + c", "abs(z)^2 + c", "conj(z)^3 + c/z", "z - (z^3 - 1)/(3z^2)", "z^2 + c; abs(z)^2 + c"] {
            let p = Program::parse(f).unwrap();
            assert!(p.dd_capable(), "{f}");
            let mut sd = vec![];
            let v = p.eval_dd(1, Cd::from_c(z), Cd::from_c(c), &mut sd).to_c();
            assert!((v - p.eval_at(1, z, c, &mut s)).norm() < 1e-12, "{f}");
        }
        assert!(!Program::parse("c*sin(z)").unwrap().dd_capable());
        assert!(!Program::parse("z^0.5 + c").unwrap().dd_capable());
        // Perturbation rules match direct differences at a moderate δ.
        for f in ["z - (z^3 - 1)/(3z^2)", "z^2 + c", "abs(z)^2 + c", "conj(z)^3 + c/z", "norm(z) + re(z)*c", "c*sin(z)", "cos(z) + c", "tan(z)*c", "sinh(z) + cosh(z)*c", "exp(z) + c", "log(z) + c", "sqrt(z) + c", "z^2.5 + c", "z^c"] {
            let p = Program::parse(f).unwrap();
            let (d, dc) = (C::new(3e-5, -2e-5), C::new(1e-5, 4e-5));
            let direct = p.eval(z + d, c + dc, &mut s) - p.eval(z, c, &mut s);
            let pert = p.eval_pert(0, z, c, d, dc, &mut vec![]);
            assert!((direct - pert).norm() < 1e-9 * direct.norm().max(1e-12) + 1e-14, "{f}: direct {direct} vs pert {pert}");
        }
        // Hybrid: stages alternate per iteration.
        let h = Program::parse("z^2 + c; abs(z)^2 + c").unwrap();
        let (z1, c1) = (C::new(0.3, -0.7), C::new(-0.4, 0.2));
        assert!((h.eval_at(0, z1, c1, &mut s) - (z1 * z1 + c1)).norm() < 1e-12);
        assert!((h.eval_at(1, z1, c1, &mut s) - (C::new(0.3, 0.7).powi(2) + c1)).norm() < 1e-12);
        assert!((h.eval_at(2, z1, c1, &mut s) - (z1 * z1 + c1)).norm() < 1e-12);
        assert!(Program::parse("z^2 + c; foo(z)").is_err());
        for bad in ["", "z +", "foo(z)", "sin z", "(z", "z)", "2 ** z"] {
            assert!(Program::parse(bad).is_err(), "{bad}");
        }
        for p in PRESETS {
            Program::parse(p.formula).unwrap();
        }
        // Newton z³−1 converges to the three cube roots of unity from the right starting points.
        let newton = Program::parse("z - (z^3 - 1)/(3z^2)").unwrap();
        let mut st = newton.stack();
        for (z0, root) in [(C::new(2., 0.1), C::new(1., 0.)), (C::new(-1., 1.5), C::new(-0.5, 0.75f64.sqrt())), (C::new(-1., -1.5), C::new(-0.5, -0.75f64.sqrt()))] {
            let (n, _, s, z) = iterate(&newton, z0, C::new(0., 0.), 100, 1e10, 1e-24, &mut st);
            assert_eq!(s, State::Converged);
            assert!((z - root).norm() < 1e-9 && n < 30, "{z0} → {z} after {n}");
        }
    }
    #[test]
    fn mandelbrot_formula_matches_the_builtin_recurrence() {
        let p = Program::parse("z^2 + c").unwrap();
        let mut s = p.stack();
        for c in [C::new(-0.75, 0.1), C::new(0.3, 0.5), C::new(-1.76, 0.01), C::new(0.25, 0.)] {
            let (n, _, escaped, _) = escape(&p, C::new(0., 0.), c, 500, 2., &mut s);
            let mut z = C::new(0., 0.);
            let mut m = 500;
            for k in 0..500 {
                if z.norm_sqr() > 4. {
                    m = k;
                    break;
                }
                z = z * z + c;
            }
            assert_eq!((n, escaped), (m, m < 500), "{c}");
        }
    }
}
