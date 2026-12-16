//! The built-in sources as node programs made only of basic nodes: Loop / If blocks, maths and
//! Expressions (shorthand for maths nodes), comparisons, 64-bit integers (random generators),
//! arrays and Emit. Each program does what the native generator does, operation for operation,
//! so the two agree bit for bit (`presets::tests`).
use crate::math::{Settings, Source};
use crate::nodes::{Graph, Op};

pub type P = (u32, usize);
/// A small graph builder with automatic layout.
pub struct B {
    pub g: Graph,
    col: f32,
    row: f32,
}
impl Default for B {
    fn default() -> Self {
        Self { g: Graph { enabled: true, ..Default::default() }, col: 20., row: 40. }
    }
}
impl B {
    fn place(&mut self) -> [f32; 2] {
        let at = [self.col, self.row];
        self.row += 130.;
        if self.row > 1500. {
            self.row = 40.;
            self.col += 280.;
        }
        at
    }
    pub fn node(&mut self, op: Op, text: &str, params: &[f64]) -> u32 {
        let at = self.place();
        let id = self.g.add(op, at);
        let n = self.g.nodes.last_mut().unwrap();
        n.text = text.into();
        if !params.is_empty() {
            n.params = params.to_vec();
        }
        id
    }
    pub fn link(&mut self, from: P, to: P) {
        if let Err(e) = self.g.connect(from, to) {
            panic!("program wiring {from:?} → {to:?}: {e}");
        }
    }
    pub fn k(&mut self, v: f64) -> P {
        (self.node(Op::Constant, "", &[v]), 0)
    }
    pub fn int(&mut self, v: u64) -> P {
        (self.node(Op::IntConst, &v.to_string(), &[]), 0)
    }
    /// An Expression using only `$name` pins; `ins` wires them.
    pub fn ex(&mut self, text: &str, ins: &[(&str, P)]) -> u32 {
        let id = self.node(Op::Expression, text, &[]);
        let names = self.g.node(id).unwrap().input_names();
        for (name, p) in ins {
            let port = names.iter().position(|n| n == &format!("${name}")).unwrap_or_else(|| panic!("expression has no ${name}: {text}"));
            self.link(*p, (id, port));
        }
        id
    }
    /// Output `$name` of an Expression.
    pub fn o(&self, id: u32, name: &str) -> P {
        let names = self.g.node(id).unwrap().output_names();
        (id, names.iter().position(|n| n == &format!("${name}")).unwrap_or_else(|| panic!("no output ${name}")))
    }
    /// Loop block. Start outputs: k, values. End inputs: continue, values; outputs: values, k.
    pub fn lp(&mut self, decl: &str, count: P, init: &[P]) -> (u32, u32) {
        let s = self.node(Op::LoopStart, decl, &[]);
        let e = self.node(Op::LoopEnd, decl, &[]);
        self.link(count, (s, 0));
        for (v, p) in init.iter().enumerate() {
            self.link(*p, (s, 1 + v));
        }
        (s, e)
    }
    /// If block. Start outputs the values; end inputs / outputs the values.
    pub fn iff(&mut self, decl: &str, cond: P, init: &[P]) -> (u32, u32) {
        let s = self.node(Op::IfStart, decl, &[]);
        let e = self.node(Op::IfEnd, decl, &[]);
        self.link(cond, (s, 0));
        for (v, p) in init.iter().enumerate() {
            self.link(*p, (s, 1 + v));
        }
        (s, e)
    }
    pub fn iop(&mut self, op: f64, a: P, b: P) -> P {
        let id = self.node(Op::IntOp, "", &[op]);
        self.link(a, (id, 0));
        self.link(b, (id, 1));
        (id, 0)
    }
    pub fn i2f(&mut self, a: P) -> P {
        let id = self.node(Op::IntToFloat, "", &[]);
        self.link(a, (id, 0));
        (id, 0)
    }
    pub fn anew(&mut self, name: &str, size: P, after: Option<P>) -> P {
        let id = self.node(Op::ArrayNew, name, &[]);
        self.link(size, (id, 0));
        if let Some(a) = after {
            self.link(a, (id, 1));
        }
        (id, 0)
    }
    pub fn aget(&mut self, name: &str, idx: P, after: P) -> P {
        let id = self.node(Op::ArrayGet, name, &[]);
        self.link(idx, (id, 0));
        self.link(after, (id, 1));
        (id, 0)
    }
    pub fn aset(&mut self, name: &str, idx: P, v: P, after: P) -> P {
        let id = self.node(Op::ArraySet, name, &[]);
        self.link(idx, (id, 0));
        self.link(v, (id, 1));
        self.link(after, (id, 2));
        (id, 0)
    }
    /// Emit one sample: the ten values (None = 0), a status code, ordering.
    pub fn emit(&mut self, fields: [Option<P>; 10], status: P, after: Option<P>, escape: bool) -> P {
        let id = self.node(Op::Emit, "", &[f64::from(u8::from(escape))]);
        for (k, f) in fields.iter().enumerate() {
            if let Some(p) = f {
                self.link(*p, (id, k));
            }
        }
        self.link(status, (id, 10));
        if let Some(a) = after {
            self.link(a, (id, 11));
        }
        (id, 0)
    }
    pub fn face(&mut self, t: [P; 3], after: P) -> P {
        let id = self.node(Op::EmitFace, "", &[]);
        for (k, p) in t.iter().enumerate() {
            self.link(*p, (id, k));
        }
        self.link(after, (id, 3));
        (id, 0)
    }
    /// 64-bit LCG step: s·6364136223846793005 + 1 (wrapping).
    pub fn lcg(&mut self, s: P) -> P {
        let m = self.int(6364136223846793005);
        let one = self.int(1);
        let t = self.iop(2., s, m);
        self.iop(0., t, one)
    }
    /// xorshift64 step: s ^= s << 13; s ^= s >> 7; s ^= s << 17.
    pub fn xorshift(&mut self, s: P) -> P {
        let (a, b, c) = (self.int(13), self.int(7), self.int(17));
        let t = self.iop(4., s, a);
        let s = self.iop(3., s, t);
        let t = self.iop(5., s, b);
        let s = self.iop(3., s, t);
        let t = self.iop(4., s, c);
        self.iop(3., s, t)
    }
    /// Integer >> k, as a real.
    pub fn bits(&mut self, s: P, k: u64) -> P {
        let kk = self.int(k);
        let t = self.iop(5., s, kk);
        self.i2f(t)
    }
}
pub fn num(x: f64) -> String {
    if x.is_nan() {
        "(0/0)".into()
    } else if x.is_infinite() {
        if x > 0. { "(1/0)".into() } else { "(-1/0)".into() }
    } else {
        format!("({x:?})")
    }
}
/// `lo + (hi − lo)·$var/(count − 1)`, as the native grids compute their coordinates.
fn at(lo: f64, hi: f64, count: usize, var: &str) -> String {
    format!("{} + ({} - {})*${var}/{}", num(lo), num(hi), num(lo), num((count - 1) as f64))
}
/// Statements for num-complex's exp(re + im·i), corner cases included: sets `$<out>r`, `$<out>i`.
fn cexp(out: &str, re: &str, im: &str) -> String {
    format!(
        "set ${out}ri = isinf({re})\nset ${out}ng = lt({re}, 0)\nset ${out}fi = finite({im})\n\
         set ${out}c1 = ${out}ri*${out}ng*(1 - ${out}fi)\n\
         set ${out}c2 = ${out}ri*(1 - ${out}ng)*max(eq({im}, 0), 1 - ${out}fi)\n\
         set ${out}c3 = (1 - ${out}ri)*isnan({re})*eq({im}, 0)\n\
         set ${out}e = exp({re})\n\
         set ${out}r = select(${out}c1, 0, select(${out}c2 + ${out}c3, {re}, ${out}e*cos({im})))\n\
         set ${out}i = select(${out}c1, 0, select(${out}c2, select(isinf({im}), (0/0), {im}), select(${out}c3, {im}, ${out}e*sin({im}))))\n"
    )
}
/// ζ(s) with `terms` terms, as `math::zeta`: a Loop for Σ exp(−s·ln k), then the
/// Euler–Maclaurin corrections. (sr, si) must come from inside the caller's block.
fn zeta(b: &mut B, name: &str, sr: P, si: P, terms: usize) -> (P, P) {
    let nl = num((terms as f64).ln());
    let n1 = b.k((terms - 1) as f64);
    let zero = b.k(0.);
    let (st, en) = b.lp(&format!("{name}: vr, vi, sr, si"), n1, &[zero, zero, sr, si]);
    let body = b.ex(
        &format!("set $l = ln($k + 1)\nset $ar = -$sr*$l\nset $ai = -$si*$l\n{}set $nr = $vr + $tr\nset $ni = $vi + $ti\n0", cexp("t", "$ar", "$ai")),
        &[("k", (st, 0)), ("vr", (st, 1)), ("vi", (st, 2)), ("sr", (st, 3)), ("si", (st, 4))],
    );
    let (nr, ni) = (b.o(body, "nr"), b.o(body, "ni"));
    b.link(nr, (en, 1));
    b.link(ni, (en, 2));
    let coeff = [1. / 12., -1. / 720., 1. / 30240., -1. / 1209600., 1. / 47900160., -691. / 1307674368000.];
    let mut t = format!(
        "set $pole = lt(hypot($sr - 1, $si - 0), 1e-10)\n\
         set $ur = (1 - $sr)*{nl}\nset $ui = (0 - $si)*{nl}\n{}\
         set $dr = $sr - 1\nset $di = $si - 0\nset $dn = $dr*$dr + $di*$di\n\
         set $qr = ($Ar*$dr + $Ai*$di)/$dn\nset $qi = ($Ai*$dr - $Ar*$di)/$dn\n\
         set $mr = -$sr*{nl}\nset $mi = -$si*{nl}\n{}\
         set $hr = 0.5*$Br\nset $hi = 0.5*$Bi\n\
         set $vr = $v0r + ($qr + $hr)\nset $vi = $v0i + ($qi + $hi)\n\
         set $rr = $sr\nset $ri = $si\n",
        cexp("A", "$ur", "$ui"),
        cexp("B", "$mr", "$mi"),
    );
    for (j, c) in coeff.iter().enumerate() {
        if j > 0 {
            for add in [2 * j - 1, 2 * j] {
                t += &format!("set $xr = $sr + {}\nset $xi = $si\nset $t1 = $rr*$xr - $ri*$xi\nset $ri = $rr*$xi + $ri*$xr\nset $rr = $t1\n", num(add as f64));
            }
        }
        t += &format!(
            "set $gr = (-$sr - {})*{nl}\nset $gi = (-$si)*{nl}\n{}set $br = {}*$rr\nset $bi = {}*$ri\n\
             set $vr = $vr + ($br*$Er - $bi*$Ei)\nset $vi = $vi + ($br*$Ei + $bi*$Er)\n",
            num((2 * j + 1) as f64),
            cexp("E", "$gr", "$gi"),
            num(*c),
            num(*c)
        );
    }
    t += "set $zr = select($pole, (0/0), $vr)\nset $zi = select($pole, (0/0), $vi)\n0";
    let tail = b.ex(&t, &[("sr", (en, 2)), ("si", (en, 3)), ("v0r", (en, 0)), ("v0i", (en, 1))]);
    (b.o(tail, "zr"), b.o(tail, "zi"))
}
/// The program for a built-in source (with its current settings).
pub fn build(s: &Settings) -> Option<Graph> {
    let mut b = B::default();
    match s.source {
        Source::Mandelbrot | Source::Julia if s.hyper >= 4 => hypercube(&mut b, s),
        Source::Mandelbrot | Source::Julia => escape_grid(&mut b, s),
        Source::QuadraticOrbit | Source::AdditiveZeta => orbit_list(&mut b, s),
        Source::Lissajous => lissajous(&mut b, s),
        Source::Zeta | Source::ZetaPath => zeta_grid(&mut b, s),
        Source::Logistic => logistic(&mut b, s),
        Source::SierpinskiTriangle | Source::SierpinskiCarpet | Source::Vicsek | Source::CantorDust | Source::KochSnowflake => chaos(&mut b, s),
        Source::MandelbulbOrbit => bulb_orbit(&mut b, s),
        Source::Mandelbulb => bulb_volume(&mut b, s),
        Source::MandelbrotBifurcation => bifurcation(&mut b, s),
        Source::Null => return None,
    }
    Some(b.g)
}
fn escape_grid(b: &mut B, s: &Settings) {
    let n = s.resolution;
    let julia = s.source == Source::Julia;
    let radius = if julia { num_complex::Complex64::new(s.c[0], s.c[1]).norm().max(2.) } else { 2. };
    let r2 = num(radius * radius);
    let nn = b.k(n as f64);
    let (ys, _) = b.lp("rows", nn, &[]);
    let sy = b.ex(&format!("set $v = {}\n$v", at(s.bounds[2], s.bounds[3], n, "y")), &[("y", (ys, 0))]);
    let (xs, _) = b.lp("cols: sy", nn, &[(sy, 0)]);
    let sx = b.ex(&at(s.bounds[0], s.bounds[1], n, "x"), &[("x", (xs, 0))]);
    let steps = b.k(s.steps as f64);
    let (cr, ci, zero) = (b.k(s.c[0]), b.k(s.c[1]), b.k(0.));
    let init = if julia { [(sx, 0), (xs, 1), cr, ci] } else { [zero, zero, (sx, 0), (xs, 1)] };
    let (is, ie) = b.lp("orbit: zr, zi, kr, ki", steps, &init);
    let step = b.ex(
        &format!("set $nr = ($zr*$zr - $zi*$zi) + $kr\nset $ni = ($zr*$zi + $zi*$zr) + $ki\nle($zr*$zr + $zi*$zi, {r2})"),
        &[("zr", (is, 1)), ("zi", (is, 2)), ("kr", (is, 3)), ("ki", (is, 4))],
    );
    b.link((step, 0), (ie, 0));
    let (nr, ni) = (b.o(step, "nr"), b.o(step, "ni"));
    b.link(nr, (ie, 1));
    b.link(ni, (ie, 2));
    let fin = b.ex(&format!("set $m = hypot($zr, $zi)\nset $p = atan2($zi, $zr)\nselect(gt($zr*$zr + $zi*$zi, {r2}), 1, 0)"), &[("zr", (ie, 0)), ("zi", (ie, 1))]);
    let (m, p) = (b.o(fin, "m"), b.o(fin, "p"));
    b.emit([Some((sx, 0)), Some((xs, 1)), Some((ie, 0)), Some((ie, 1)), Some(m), Some(p), Some((ie, 4)), None, None, None], (fin, 0), None, true);
}
fn orbit_list(b: &mut B, s: &Settings) {
    let zeta_orbit = s.source == Source::AdditiveZeta;
    let count = b.k((s.steps + 1) as f64);
    let (cr, ci, zero) = (b.k(s.c[0]), b.k(s.c[1]), b.k(0.));
    let (st, en) = b.lp("orbit: zr, zi, cr, ci", count, &[zero, zero, cr, ci]);
    // A non-finite z ends the list before it; |z| past the limit ends it after it.
    let limit = num(if zeta_orbit { 50. } else { 2. });
    let chk = b.ex(&format!("set $m = hypot($zr, $zi)\nset $p = atan2($zi, $zr)\nset $ok = finite($zr)*finite($zi)\nset $go = $ok*(1 - gt($m, {limit}))\nset $st = {}\n$ok", if zeta_orbit { "0".to_string() } else { format!("select(gt($m, {limit}), 1, 0)") }), &[("zr", (st, 1)), ("zi", (st, 2))]);
    let (is, _) = b.iff("ok: zr, zi", (chk, 0), &[(st, 1), (st, 2)]);
    let (m, p, status) = (b.o(chk, "m"), b.o(chk, "p"), b.o(chk, "st"));
    b.emit([Some((st, 3)), Some((st, 4)), Some((is, 0)), Some((is, 1)), Some(m), Some(p), Some((st, 0)), None, None, None], status, None, false);
    let go = b.o(chk, "go");
    b.link(go, (en, 0));
    let next = if zeta_orbit {
        let (wr, wi) = zeta(b, "zeta", (st, 1), (st, 2), 64);
        b.ex("set $nr = ($zr + $wr) + $cr\nset $ni = ($zi + $wi) + $ci\n0", &[("zr", (st, 1)), ("zi", (st, 2)), ("wr", wr), ("wi", wi), ("cr", (st, 3)), ("ci", (st, 4))])
    } else {
        b.ex("set $nr = ($zr*$zr - $zi*$zi) + $cr\nset $ni = ($zr*$zi + $zi*$zr) + $ci\n0", &[("zr", (st, 1)), ("zi", (st, 2)), ("cr", (st, 3)), ("ci", (st, 4))])
    };
    let (a, c) = (b.o(next, "nr"), b.o(next, "ni"));
    b.link(a, (en, 1));
    b.link(c, (en, 2));
}
fn lissajous(b: &mut B, s: &Settings) {
    let m = s.resolution * 12;
    let count = b.k(m as f64);
    let (st, _) = b.lp("curve", count, &[]);
    let e = b.ex(
        &format!(
            "set $t = {}*$i/{}\nset $x = sin({}*$t + {})\nset $y = sin({}*$t)\nset $d = sin({}*$t)\nset $m = hypot($x, $y)\nset $p = atan2($y, $x)\n2",
            num(std::f64::consts::TAU), num((m - 1) as f64), num(s.frequency[0]), num(s.phase), num(s.frequency[1]), num(s.frequency[2])
        ),
        &[("i", (st, 0))],
    );
    let f = |nm: &str| Some(b.o(e, nm));
    let fields = [f("t"), None, f("x"), f("y"), f("m"), f("p"), Some((st, 0)), f("t"), f("d"), None];
    b.emit(fields, (e, 0), None, false);
}
fn zeta_grid(b: &mut B, s: &Settings) {
    let n = s.resolution;
    let grid = s.source == Source::Zeta;
    let nn = b.k(n as f64);
    let (ys, _) = b.lp("rows", nn, &[]);
    let sy = b.ex(&format!("set $v = {}\n$v", at(s.bounds[2], s.bounds[3], n, "y")), &[("y", (ys, 0))]);
    let width = b.k(if grid { n as f64 } else { 1. });
    let (xs, _) = b.lp("cols: sy, yi", width, &[(sy, 0), (ys, 0)]);
    let sx = if grid { b.ex(&at(s.bounds[0], s.bounds[1], n, "x"), &[("x", (xs, 0))]) } else { b.ex(&format!("set $u = $x\n{}", num(s.c[0])), &[("x", (xs, 0))]) };
    let (zr, zi) = zeta(b, "z64", (sx, 0), (xs, 1), 64);
    let (wr, wi) = zeta(b, "z96", (sx, 0), (xs, 1), 96);
    let chk = b.ex(
        "set $err = hypot($zr - $wr, $zi - $wi)\nset $m = hypot($zr, $zi)\nset $p = atan2($zi, $zr)\nselect(1 - finite($zr)*finite($zi), 4, select(gt($err, 1e-7*(1 + $m)), 3, 2))",
        &[("zr", zr), ("zi", zi), ("wr", wr), ("wi", wi)],
    );
    let f = |nm: &str| Some(b.o(chk, nm));
    let fields = [Some((sx, 0)), Some((xs, 1)), Some(zr), Some(zi), f("m"), f("p"), Some((xs, 2)), None, f("err"), None];
    b.emit(fields, (chk, 0), None, false);
}
fn logistic(b: &mut B, s: &Settings) {
    let m = s.resolution * 3;
    let count = b.k(m as f64);
    let (rs, _) = b.lp("params", count, &[]);
    let r = b.ex(&format!("set $r = {}\nge($r, 0)*le($r, 4)", at(s.bounds[0], s.bounds[1], m, "i")), &[("i", (rs, 0))]);
    let rr = b.o(r, "r");
    let (is, _) = b.iff("inrange: r", (r, 0), &[rr]);
    let total = b.k((s.steps + 80) as f64);
    let half = b.k(0.5);
    let (ls, le) = b.lp("iterate: x, r", total, &[half, (is, 0)]);
    let step = b.ex(&format!("set $xn = $r*$x*(1 - $x)\nge($j, {})", s.steps), &[("r", (ls, 2)), ("x", (ls, 1)), ("j", (ls, 0))]);
    let xn = b.o(step, "xn");
    b.link(xn, (le, 1));
    let (ks, _) = b.iff("keep: x, r, j", (step, 0), &[xn, (ls, 2), (ls, 0)]);
    let e = b.ex("set $m = hypot($r, $x)\nset $p = atan2($x, $r)\n5", &[("r", (ks, 1)), ("x", (ks, 0))]);
    let (mm, p) = (b.o(e, "m"), b.o(e, "p"));
    b.emit([Some((ks, 1)), None, Some((ks, 1)), Some((ks, 0)), Some(mm), Some(p), Some((ks, 2)), Some((ks, 1)), None, None], (e, 0), None, false);
}
/// 4-D / 5-D Mandelbrot–Julia: xorshift draws, bounded-orbit test, keep until n²·4.
fn hypercube(b: &mut B, s: &Settings) {
    let n = s.resolution;
    let julia = s.source == Source::Julia;
    let (cb, zb) = if julia { ([-2.0, 0.6, -1.2, 1.2], s.bounds) } else { (s.bounds, [-1.5, 1.5, -1.5, 1.5]) };
    let target = n * n * 4;
    let tries = b.k((target * 40) as f64);
    let seed = b.int(0x2545_F491_4F6C_DD1D);
    let zero = b.k(0.);
    let (ts, te) = b.lp("tries: seed, rows", tries, &[seed, zero]);
    let mut st = (ts, 1);
    let names = ["u0", "u1", "u2", "u3", "u4"];
    let mut u = vec![];
    for k in 0..if s.hyper >= 5 { 5 } else { 4 } {
        st = b.xorshift(st);
        let v = b.bits(st, 11);
        u.push((names[k], (b.ex("$v/9007199254740992", &[("v", v)]), 0)));
    }
    let pts = b.ex(
        &format!(
            "set $cr = {} + ({} - {})*$u0\nset $ci = {} + ({} - {})*$u1\nset $zr = {} + ({} - {})*$u2\nset $zi = {} + ({} - {})*$u3\nset $p = {}\n0",
            num(cb[0]), num(cb[1]), num(cb[0]), num(cb[2]), num(cb[3]), num(cb[2]), num(zb[0]), num(zb[1]), num(zb[0]), num(zb[2]), num(zb[3]), num(zb[2]),
            if s.hyper >= 5 { "2 + 2*$u4" } else { "2" }
        ),
        &u,
    );
    let (cr, ci, zr, zi, p) = (b.o(pts, "cr"), b.o(pts, "ci"), b.o(pts, "zr"), b.o(pts, "zi"), b.o(pts, "p"));
    let steps = b.k(s.steps as f64);
    let (is, ie) = b.lp("orbit: zr, zi, cr, ci, p", steps, &[zr, zi, cr, ci, p]);
    // z·z + c, or (num-complex powf) from_polar(|z|^p, arg(z)·p) + c (exponent 0 → 1).
    let step = b.ex(
        "set $sq = eq($p, 2)\nset $pz = eq($p, 0)\nset $r = hypot($zr, $zi)\nset $t = atan2($zi, $zr)\nset $rp = pow($r, $p)\nset $tp = $t*$p\n\
         set $wr = select($pz, 1, $rp*cos($tp))\nset $wi = select($pz, 0, $rp*sin($tp))\n\
         set $nr = select($sq, $zr*$zr - $zi*$zi, $wr) + $cr\nset $ni = select($sq, $zr*$zi + $zi*$zr, $wi) + $ci\nle($zr*$zr + $zi*$zi, 4)",
        &[("zr", (is, 1)), ("zi", (is, 2)), ("cr", (is, 3)), ("ci", (is, 4)), ("p", (is, 5))],
    );
    b.link((step, 0), (ie, 0));
    let (nr, ni) = (b.o(step, "nr"), b.o(step, "ni"));
    b.link(nr, (ie, 1));
    b.link(ni, (ie, 2));
    let fin = b.ex(&format!("set $m = hypot($zr, $zi)\nset $ph = atan2($zi, $zr)\nset $ok = le($zr*$zr + $zi*$zi, 4)\nset $rows = $n + $ok\nset $more = lt($rows, {target})\n$ok"), &[("zr", (ie, 0)), ("zi", (ie, 1)), ("n", (ts, 2))]);
    let (ks, _) = b.iff("bounded: k", (fin, 0), &[(ie, 5)]);
    let (m, ph) = (b.o(fin, "m"), b.o(fin, "ph"));
    let status = b.k(8.);
    b.emit([Some(cr), Some(ci), Some(zr), Some(zi), Some(m), Some(ph), Some((ks, 0)), Some(p), None, Some(p)], status, None, true);
    let more = b.o(fin, "more");
    b.link(more, (te, 0));
    b.link(st, (te, 1));
    let rows = b.o(fin, "rows");
    b.link(rows, (te, 2));
}
/// Chaos-game constructions (Sierpinski family, Koch) from the shared LCG stream.
fn chaos(b: &mut B, s: &Settings) {
    let n = s.resolution;
    let depth = s.steps.min(24);
    let koch = s.source == Source::KochSnowflake;
    let points = b.k((n * n) as f64);
    let seed = b.int(if koch { 11 } else { 7 });
    let (ps, pe) = b.lp("points: seed", points, &[seed]);
    let r3 = 1.732_050_807_568_877_2_f64;
    let s1 = b.lcg((ps, 1));
    let (x0, y0, after_start) = if koch {
        let v = b.bits(s1, 33);
        let z = b.ex("mod($v, 1000)/1000", &[("v", v)]);
        let zero = b.ex("0*$v", &[("v", v)]);
        ((z, 0), (zero, 0), s1)
    } else {
        let v1 = b.bits(s1, 32);
        let s2 = b.lcg(s1);
        let v2 = b.bits(s2, 32);
        let pre = if s.source == Source::SierpinskiTriangle {
            "set $x = $a/4294967295\nset $y = $b/4294967295\nset $f = gt($x + $y, 1)\nset $x0 = select($f, 1 - $x, $x)\nset $y0 = select($f, 1 - $y, $y)\nset $ox = $x0 + $y0*0.5\nset $oy = $y0*(sqrt(3)/2)\n0"
        } else {
            "set $ox = $a/4294967295\nset $oy = $b/4294967295\n0"
        };
        let e = b.ex(pre, &[("a", v1), ("b", v2)]);
        (b.o(e, "ox"), b.o(e, "oy"), s2)
    };
    let d = b.k(depth as f64);
    let (ls, le) = b.lp("levels: x, y, seed", d, &[x0, y0, after_start]);
    let sn = b.lcg((ls, 3));
    let v = b.bits(sn, if koch { 33 } else { 32 });
    let body = if koch {
        let third = 1. / 3.;
        let up = num_complex::Complex64::new(0.5, r3 / 2.) * third;
        let down = num_complex::Complex64::new(0.5, -r3 / 2.) * third;
        let maps = [([0., 0.], [third, 0.]), ([third, 0.], [up.re, up.im]), ([0.5, r3 / 6.], [down.re, down.im]), ([2. * third, 0.], [third, 0.])];
        let pick = |vals: [f64; 4]| format!("select(eq($m, 0), {}, select(eq($m, 1), {}, select(eq($m, 2), {}, {})))", num(vals[0]), num(vals[1]), num(vals[2]), num(vals[3]));
        format!(
            "set $m = mod($v, 4)\nset $ar = {}\nset $ai = {}\nset $br = {}\nset $bi = {}\nset $nx = $ar + ($br*$x - $bi*$y)\nset $ny = $ai + ($br*$y + $bi*$x)\n0",
            pick(maps.map(|m| m.0[0])), pick(maps.map(|m| m.0[1])), pick(maps.map(|m| m.1[0])), pick(maps.map(|m| m.1[1]))
        )
    } else {
        let cells: Vec<[String; 2]> = match s.source {
            Source::SierpinskiCarpet => [[0., 0.], [1., 0.], [2., 0.], [0., 1.], [2., 1.], [0., 2.], [1., 2.], [2., 2.]].iter().map(|c| [num(c[0]), num(c[1])]).collect(),
            Source::Vicsek => [[0., 0.], [2., 0.], [1., 1.], [0., 2.], [2., 2.]].iter().map(|c| [num(c[0]), num(c[1])]).collect(),
            Source::CantorDust => [[0., 0.], [2., 0.], [0., 2.], [2., 2.]].iter().map(|c| [num(c[0]), num(c[1])]).collect(),
            _ => vec![["0".into(), "0".into()], ["1".into(), "0".into()], ["0.5".into(), "(sqrt(3)/2)".into()]],
        };
        let len = cells.len();
        let chain = |k: usize| {
            let mut e = cells[len - 1][k].clone();
            for (i, c) in cells.iter().enumerate().rev().skip(1) {
                e = format!("select(eq($m, {i}), {}, {e})", c[k]);
            }
            e
        };
        let div = if s.source == Source::SierpinskiTriangle { "2" } else { "3" };
        format!("set $m = mod($v, {len})\nset $nx = ($x + {})/{div}\nset $ny = ($y + {})/{div}\n0", chain(0), chain(1))
    };
    let e = b.ex(&body, &[("v", v), ("x", (ls, 1)), ("y", (ls, 2))]);
    let (nx, ny) = (b.o(e, "nx"), b.o(e, "ny"));
    b.link(nx, (le, 1));
    b.link(ny, (le, 2));
    b.link(sn, (le, 3));
    let (fx, fy, last_seed) = if koch {
        let se = b.lcg((le, 2));
        let v = b.bits(se, 33);
        let fr = |e: usize| {
            let a = crate::koch::VERTICES[e];
            let c = crate::koch::VERTICES[(e + 1) % 3];
            ([a[0], a[1]], [c[0] - a[0], c[1] - a[1]])
        };
        let fs = [fr(0), fr(1), fr(2)];
        let pick = |vals: [f64; 3]| format!("select(eq($e, 0), {}, select(eq($e, 1), {}, {}))", num(vals[0]), num(vals[1]), num(vals[2]));
        let place = b.ex(
            &format!(
                "set $e = mod($v, 3)\nset $ar = {}\nset $ai = {}\nset $dr = {}\nset $di = {}\nset $px = $ar + ($dr*$x - $di*$y)\nset $py = $ai + ($dr*$y + $di*$x)\n0",
                pick(fs.map(|f| f.0[0])), pick(fs.map(|f| f.0[1])), pick(fs.map(|f| f.1[0])), pick(fs.map(|f| f.1[1]))
            ),
            &[("v", v), ("x", (le, 0)), ("y", (le, 1))],
        );
        (b.o(place, "px"), b.o(place, "py"), se)
    } else {
        ((le, 0), (le, 1), (le, 2))
    };
    let inb = b.ex(
        &format!("set $m = hypot($x, $y)\nset $p = atan2($y, $x)\nge($x, {})*le($x, {})*ge($y, {})*le($y, {})", num(s.bounds[0]), num(s.bounds[1]), num(s.bounds[2]), num(s.bounds[3])),
        &[("x", fx), ("y", fy)],
    );
    let (ks, _) = b.iff("inside: x, y", (inb, 0), &[fx, fy]);
    let (m, p) = (b.o(inb, "m"), b.o(inb, "p"));
    let (dd, one, status) = (b.k(depth as f64), b.k(1.), b.k(7.));
    b.emit([Some((ks, 0)), Some((ks, 1)), Some((ks, 0)), Some((ks, 1)), Some(m), Some(p), Some(dd), Some(one), None, None], status, None, false);
    b.link(last_seed, (pe, 1));
}
/// One Mandelbulb step on ($x, $y, $z) with centre ($cx, $cy, $cz), as `bulb::step`.
fn bulb_step(power: u32) -> String {
    let p = num(power as f64);
    format!(
        "set $r = sqrt($x*$x + $y*$y + $z*$z)\nset $tiny = lt($r, 1e-30)\nset $t = acos(clamp($z/$r, -1, 1))*{p}\nset $f = atan2($y, $x)*{p}\nset $rp = powi($r, {p})\n\
         set $nx = select($tiny, $cx, $rp*sin($t)*cos($f) + $cx)\nset $ny = select($tiny, $cy, $rp*sin($t)*sin($f) + $cy)\nset $nz = select($tiny, $cz, $rp*cos($t) + $cz)\n"
    )
}
fn bulb_orbit(b: &mut B, s: &Settings) {
    let c = s.bulb_center;
    let count = b.k((s.steps + 1) as f64);
    let (zero, cx, cy, cz) = (b.k(0.), b.k(c[0]), b.k(c[1]), b.k(c[2]));
    let (st, en) = b.lp("orbit: x, y, z, cx, cy, cz", count, &[zero, zero, zero, cx, cy, cz]);
    let e = b.ex(
        &format!("{}set $ok = finite($r)\nset $esc = gt($r, 2)\nset $go = $ok*(1 - $esc)\nset $p = atan2($y, $x)\n$ok", bulb_step(s.bulb_power)),
        &[("x", (st, 1)), ("y", (st, 2)), ("z", (st, 3)), ("cx", (st, 4)), ("cy", (st, 5)), ("cz", (st, 6))],
    );
    let (is, _) = b.iff("ok: x, y, z", (e, 0), &[(st, 1), (st, 2), (st, 3)]);
    let (r, p, esc) = (b.o(e, "r"), b.o(e, "p"), b.o(e, "esc"));
    b.emit([Some((st, 4)), Some((st, 5)), Some((is, 0)), Some((is, 1)), Some(r), Some(p), Some((st, 0)), None, None, Some((is, 2))], esc, None, false);
    let go = b.o(e, "go");
    b.link(go, (en, 0));
    for (k, nm) in ["nx", "ny", "nz"].iter().enumerate() {
        let o = b.o(e, nm);
        b.link(o, (en, 1 + k));
    }
}
/// Mandelbulb volume: inside flags per voxel (bulb loop), then marching tetrahedra as
/// `bulb::surface`: edge vertices in first-use order (emitted when created), outward triangles.
fn bulb_volume(b: &mut B, s: &Settings) {
    let n = s.resolution.clamp(24, 112);
    let steps = s.steps.min(64);
    let e = s.bulb_extent;
    let c = s.bulb_center;
    let h = 2. * e / (n - 1) as f64;
    let nn = n * n;
    let pos = |axis: usize, var: &str| format!("({} - {} + ${var}*{})", num(c[axis]), num(e), num(h));
    let split = |pre: &str, var: &str| format!("set ${pre}x = mod(${var}, {n})\nset ${pre}y = mod(floor(${var}/{n}), {n})\nset ${pre}z = floor(${var}/{nn})\n");
    // Phase 1: inside[id].
    let cells = b.k((n * nn) as f64);
    let made = b.anew("inside", cells, None);
    let (vs, ve) = b.lp("voxels: after", cells, &[made]);
    let ids = b.ex(&format!("{}set $px = {}\nset $py = {}\nset $pz = {}\n0", split("", "id"), pos(0, "x"), pos(1, "y"), pos(2, "z")), &[("id", (vs, 0))]);
    let (zero, st) = (b.k(0.), b.k(steps as f64));
    let (px, py, pz) = (b.o(ids, "px"), b.o(ids, "py"), b.o(ids, "pz"));
    let (bs, be) = b.lp("bulb: x, y, z, cx, cy, cz", st, &[zero, zero, zero, px, py, pz]);
    let radius = b.ex("set $r = sqrt($x*$x + $y*$y + $z*$z)\nset $ok = finite($r)*le($r, 2)\n$ok*(1 - lt($r, 1e-30))", &[("x", (bs, 1)), ("y", (bs, 2)), ("z", (bs, 3))]);
    // Match native control flow: tiny radii return c, escaped points do no trig work.
    let (ss, se) = b.iff("spherical step: nx, ny, nz, x, y, z, r", (radius, 0), &[(bs, 4), (bs, 5), (bs, 6), (bs, 1), (bs, 2), (bs, 3), b.o(radius, "r")]);
    let body = b.ex(&format!("set $t = acos(clamp($z/$r, -1, 1))*{}\nset $f = atan2($y, $x)*{}\nset $rp = powi($r, {})\nset $nx = $rp*sin($t)*cos($f) + $cx\nset $ny = $rp*sin($t)*sin($f) + $cy\nset $nz = $rp*cos($t) + $cz\n0", s.bulb_power, s.bulb_power, s.bulb_power), &[("x", (ss, 3)), ("y", (ss, 4)), ("z", (ss, 5)), ("r", (ss, 6)), ("cx", (ss, 0)), ("cy", (ss, 1)), ("cz", (ss, 2))]);
    b.link(b.o(radius, "ok"), (be, 0));
    for (k, nm) in ["nx", "ny", "nz"].iter().enumerate() {
        b.link(b.o(body, nm), (se, k));
        b.link((se, k), (be, 1 + k));
    }
    let flag = b.ex(&format!("eq($k, {steps})*le($x*$x + $y*$y + $z*$z, 4)"), &[("k", (be, 6)), ("x", (be, 0)), ("y", (be, 1)), ("z", (be, 2))]);
    let w = b.aset("inside", (vs, 0), (flag, 0), (vs, 1));
    b.link(w, (ve, 1));
    // Phase 2: the edge table (vertex id + 1 per (voxel, one of 7 offsets)).
    let offsets = [1, n, n + 1, nn, nn + 1, nn + n, nn + n + 1];
    let ecount = b.k((n * nn * 7) as f64);
    let edges = b.anew("edge", ecount, Some((ve, 0)));
    let cube = [0, 1, n, n + 1, nn, nn + 1, nn + n, nn + n + 1];
    let tets = [[0, 1, 3, 7], [0, 3, 2, 7], [0, 2, 6, 7], [0, 6, 4, 7], [0, 4, 5, 7], [0, 5, 1, 7]];
    let m = n - 1;
    let mcount = b.k((m * m * m) as f64);
    let vzero = b.k(0.);
    let (cs, ce) = b.lp("cubes: verts, after", mcount, &[vzero, edges]);
    let base = b.ex(&format!("set $x = mod($i, {m})
set $y = mod(floor($i/{m}), {m})
set $z = floor($i/{})
set $base = $z*{nn} + $y*{n} + $x
0", m * m), &[("i", (cs, 0))]);
    let bb = b.o(base, "base");
    let mut flags = vec![];
    for off in cube {
        let idx = b.ex(&format!("$b + {off}"), &[("b", bb)]);
        flags.push(b.aget("inside", (idx, 0), (cs, 2)));
    }
    let fnames = ["f0", "f1", "f2", "f3", "f4", "f5", "f6", "f7"];
    let mix = b.ex("set $s = $f0 + $f1 + $f2 + $f3 + $f4 + $f5 + $f6 + $f7\ngt($s, 0)*lt($s, 8)", &(0..8).map(|k| (fnames[k], flags[k])).collect::<Vec<_>>());
    let (ms, me) = b.iff("mixed: verts, after", (mix, 0), &[(cs, 1), (cs, 2)]);
    let (mut verts, mut after) = ((ms, 0), (ms, 1));
    for (ti, tet) in tets.iter().enumerate() {
        // a[k] / b[k]: the k-th inside / outside corner in tet order (as voxel ids).
        let mut text = String::from("set $na = $g0 + $g1 + $g2 + $g3\n");
        for (which, want) in [("a", "1"), ("b", "0")] {
            for k in 0..4 {
                let mut e = "(0/0)".to_string();
                for j in (0..4).rev() {
                    let before = if j == 0 { "0".to_string() } else { (0..j).map(|q| format!("eq($g{q}, {want})")).collect::<Vec<_>>().join(" + ") };
                    e = format!("select(eq($g{j}, {want})*eq({before}, {k}), {}, {e})", cube[tet[j]]);
                }
                text += &format!("set ${which}{k} = $base + {e}\n");
            }
        }
        text += "gt($na, 0)*lt($na, 4)";
        let gnames = ["g0", "g1", "g2", "g3"];
        let ins: Vec<(&str, P)> = (0..4).map(|k| (gnames[k], flags[tet[k]])).chain([("base", bb)]).collect();
        let t = b.ex(&text, &ins);
        let (ts, te) = b.iff(&format!("tet{ti}: verts, after"), (t, 0), &[verts, after]);
        // Edge pairs: w0 = (a0,b0); w1 = |a|=3 ? (a1,b0) : (a0,b1); w2 = |a|=1 ? (a0,b2) : |a|=3 ? (a2,b0) : (a1,b0); w3 = (a1,b1) when |a|=2.
        let pairs = b.ex(
            "set $p0 = $a0\nset $q0 = $b0\nset $p1 = select(eq($n, 3), $a1, $a0)\nset $q1 = select(eq($n, 3), $b0, $b1)\nset $p2 = select(eq($n, 1), $a0, select(eq($n, 3), $a2, $a1))\nset $q2 = select(eq($n, 1), $b2, $b0)\nset $p3 = $a1\nset $q3 = $b1\nset $two = eq($n, 2)\n0",
            &[("n", b.o(t, "na")), ("a0", b.o(t, "a0")), ("a1", b.o(t, "a1")), ("a2", b.o(t, "a2")), ("b0", b.o(t, "b0")), ("b1", b.o(t, "b1")), ("b2", b.o(t, "b2"))],
        );
        // Order the pair reads after the tet block opens.
        let gate = b.ex("$v", &[("v", (ts, 0))]);
        let (mut v, mut aft) = ((gate, 0), (ts, 1));
        let mut ids = vec![];
        for w in 0..4 {
            let (p, q) = (b.o(pairs, &format!("p{w}")), b.o(pairs, &format!("q{w}")));
            let (blk_s, blk_e) = if w == 3 {
                let two = b.o(pairs, "two");
                let none = b.k(-1.);
                let (s3, e3) = b.iff(&format!("fourth{ti}: verts, after, id"), two, &[v, aft, none]);
                v = (s3, 0);
                aft = (s3, 1);
                (Some(s3), Some(e3))
            } else {
                (None, None)
            };
            let key = b.ex(
                &format!(
                    "set $lo = min($p, $q)\nset $d = max($p, $q) - $lo\nset $slot = select(eq($d, {}), 0, select(eq($d, {}), 1, select(eq($d, {}), 2, select(eq($d, {}), 3, select(eq($d, {}), 4, select(eq($d, {}), 5, 6))))))\nset $g = $v*0\n$lo*7 + $slot",
                    offsets[0], offsets[1], offsets[2], offsets[3], offsets[4], offsets[5]
                ),
                &[("p", p), ("q", q), ("v", v)],
            );
            let have = b.aget("edge", (key, 0), aft);
            let fresh = b.ex("eq($h, 0)", &[("h", have)]);
            let (fs, fe) = b.iff(&format!("vertex{ti}x{w}: verts, id, after"), (fresh, 0), &[v, have, aft]);
            let mid = b.ex(
                &format!(
                    "{}{}set $mx = ({} + {})*0.5\nset $my = ({} + {})*0.5\nset $mz = ({} + {})*0.5\nset $m = sqrt(0 + $mx*$mx + $my*$my + $mz*$mz)\nset $ph = atan2($my, $mx)\n$v + 1",
                    split("a", "p"), split("b", "q"), pos(0, "ax"), pos(0, "bx"), pos(1, "ay"), pos(1, "by"), pos(2, "az"), pos(2, "bz")
                ),
                &[("p", p), ("q", q), ("v", (fs, 0))],
            );
            let (stc, pw, hh, s9) = (b.k(steps as f64), b.k(s.bulb_power as f64), b.k(h), b.k(9.));
            let em = b.emit([Some(b.o(mid, "mx")), Some(b.o(mid, "my")), None, None, Some(b.o(mid, "m")), Some(b.o(mid, "ph")), Some(stc), Some(pw), Some(hh), Some(b.o(mid, "mz"))], s9, Some((fs, 2)), false);
            let wr = b.aset("edge", (key, 0), (mid, 0), em);
            b.link((mid, 0), (fe, 0));
            b.link((mid, 0), (fe, 1));
            b.link(wr, (fe, 2));
            let id = b.ex("$h - 1", &[("h", (fe, 1))]);
            v = (fe, 0);
            aft = (fe, 2);
            let mut idp = (id, 0);
            if let (Some(_), Some(e3)) = (blk_s, blk_e) {
                // The fourth vertex exists only for |a| = 2; its id leaves through the block end.
                b.link(v, (e3, 0));
                b.link(aft, (e3, 1));
                b.link(idp, (e3, 2));
                v = (e3, 0);
                aft = (e3, 1);
                idp = (e3, 2);
            }
            ids.push(idp);
        }
        // Faces: [w0, w1, w2], and for |a| = 2 also [w1, w3, w2]; each turned outward.
        let orient = |b: &mut B, t: [usize; 3], ids: &[P], aft: P| -> P {
            let pins: Vec<(String, P)> = (0..3)
                .flat_map(|k| {
                    let w = t[k];
                    vec![(format!("p{k}"), b.o(pairs, &format!("p{w}"))), (format!("q{k}"), b.o(pairs, &format!("q{w}"))), (format!("i{k}"), ids[w])]
                })
                .collect();
            let mut text = String::new();
            for k in 0..3 {
                text += &split(&format!("u{k}"), &format!("p{k}"));
                text += &split(&format!("v{k}"), &format!("q{k}"));
                text += &format!(
                    "set $m{k}x = ({} + {})*0.5\nset $m{k}y = ({} + {})*0.5\nset $m{k}z = ({} + {})*0.5\n",
                    pos(0, &format!("u{k}x")), pos(0, &format!("v{k}x")), pos(1, &format!("u{k}y")), pos(1, &format!("v{k}y")), pos(2, &format!("u{k}z")), pos(2, &format!("v{k}z"))
                );
            }
            text += &split("oa", "a0");
            text += &split("ob", "b0");
            text += &format!(
                "set $ex = $m1x - $m0x\nset $ey = $m1y - $m0y\nset $ez = $m1z - $m0z\nset $fx = $m2x - $m0x\nset $fy = $m2y - $m0y\nset $fz = $m2z - $m0z\n\
                 set $cx = $ey*$fz - $ez*$fy\nset $cy = $ez*$fx - $ex*$fz\nset $cz = $ex*$fy - $ey*$fx\n\
                 set $ox = {} - {}\nset $oy = {} - {}\nset $oz = {} - {}\n\
                 set $flip = lt(0 + $cx*$ox + $cy*$oy + $cz*$oz, 0)\nset $t1 = select($flip, $i2, $i1)\nset $t2 = select($flip, $i1, $i2)\n$i0",
                pos(0, "obx"), pos(0, "oax"), pos(1, "oby"), pos(1, "oay"), pos(2, "obz"), pos(2, "oaz")
            );
            let mut ins: Vec<(&str, P)> = pins.iter().map(|(n, p)| (n.as_str(), *p)).collect();
            let (a0, b0) = (b.o(t_node(b, pairs), "p0"), b.o(t_node(b, pairs), "q0"));
            ins.push(("a0", a0));
            ins.push(("b0", b0));
            let f = b.ex(&text, &ins);
            let (t1, t2) = (b.o(f, "t1"), b.o(f, "t2"));
            b.face([(f, 0), t1, t2], aft)
        };
        let f1 = orient(b, [0, 1, 2], &ids, aft);
        let two = b.o(pairs, "two");
        let (fs, fe) = b.iff(&format!("second{ti}: after"), two, &[f1]);
        let f2 = orient(b, [1, 3, 2], &ids, (fs, 0));
        b.link(f2, (fe, 0));
        b.link(v, (te, 0));
        b.link((fe, 0), (te, 1));
        verts = (te, 0);
        after = (te, 1);
    }
    b.link(verts, (me, 0));
    b.link(after, (me, 1));
    b.link((me, 0), (ce, 1));
    b.link((me, 1), (ce, 2));
}
/// The pair node itself (its $p0 is a0 and $q0 is b0).
fn t_node(_b: &B, pairs: u32) -> u32 {
    pairs
}
/// One `bifurcation::orbit`: burn-in, a 2·keep tail into arrays tr/ti (with the Lyapunov sum),
/// then the period. Returns (ok, period, lyapunov, after) pins; tail values at keep..2·keep.
fn bif_step(ly: bool) -> String {
    format!("set $nr = ($zr*$zr - $zi*$zi) + $cr\nset $ni = ($zr*$zi + $zi*$zr) + $ci\n{}(1 - gt($nr*$nr + $ni*$ni, 4))*finite($nr)", if ly { "set $l = $ly + ln(max(2*hypot($nr, $ni), 1e-30))\n" } else { "" })
}
fn bif_burn(b: &mut B, name: &str, cr: P, ci: P, burn: usize) -> (P, P, P) {
    let zero = b.k(0.);
    let nb = b.k(burn as f64);
    let (bs, be) = b.lp(&format!("{name}burn: zr, zi, cr, ci"), nb, &[zero, zero, cr, ci]);
    // z = z·z + c, then give up when |z|² > 4 or Re z is not finite (as the native orbit).
    let s1 = b.ex(&bif_step(false), &[("zr", (bs, 1)), ("zi", (bs, 2)), ("cr", (bs, 3)), ("ci", (bs, 4))]);
    b.link((s1, 0), (be, 0));
    let (a, c) = (b.o(s1, "nr"), b.o(s1, "ni"));
    b.link(a, (be, 1));
    b.link(c, (be, 2));
    let ok1 = b.ex(&format!("eq($k, {burn})"), &[("k", (be, 4))]);
    ((be, 0), (be, 1), (ok1, 0))
}
fn bif_orbit(b: &mut B, name: &str, cr: P, ci: P, burn: usize, keep: usize, after: P, prepared: Option<(P, P, P)>, scratch: (&str, &str)) -> (P, P, P, P) {
    let zero = b.k(0.);
    let (zr, zi, ok) = prepared.unwrap_or_else(|| bif_burn(b, name, cr, ci, burn));
    let (os, oe) = b.iff(&format!("{name}alive: zr, zi, cr, ci, ok, lyap, period, after"), ok, &[zr, zi, cr, ci, zero, zero, zero, after]);
    // The 2·keep tail into tr / ti, with the Lyapunov sum.
    let nt = b.k((2 * keep) as f64);
    let (ts, tend) = b.lp(&format!("{name}tail: zr, zi, cr, ci, lyap, after"), nt, &[(os, 0), (os, 1), (os, 2), (os, 3), (os, 5), (os, 7)]);
    let s2 = b.ex(&bif_step(true), &[("zr", (ts, 1)), ("zi", (ts, 2)), ("cr", (ts, 3)), ("ci", (ts, 4)), ("ly", (ts, 5))]);
    let (nr, ni, l) = (b.o(s2, "nr"), b.o(s2, "ni"), b.o(s2, "l"));
    let w1 = b.aset(scratch.0, (ts, 0), nr, (ts, 6));
    let w2 = b.aset(scratch.1, (ts, 0), ni, w1);
    b.link((s2, 0), (tend, 0));
    b.link(nr, (tend, 1));
    b.link(ni, (tend, 2));
    b.link(l, (tend, 5));
    b.link(w2, (tend, 6));
    // Period: the first p in 1..=keep with |t[j] − t[j−p]| < 1e-6·(1 + |t[j]|) for every j in
    // keep..2·keep. The outer loop stops at the first p that passes.
    let pk = b.k(keep as f64);
    let (ps, pe) = b.lp(&format!("{name}period: after"), pk, &[(tend, 5)]);
    let (js, je) = b.lp(&format!("{name}check: p, after"), pk, &[(ps, 0), (ps, 1)]);
    let idx = b.ex(&format!("set $j = {keep} + $k\nset $q = $j - ($p + 1)\n0"), &[("k", (js, 0)), ("p", (js, 1))]);
    let (jj, qq) = (b.o(idx, "j"), b.o(idx, "q"));
    let ar = b.aget(scratch.0, jj, (js, 2));
    let ai = b.aget(scratch.1, jj, ar);
    let br = b.aget(scratch.0, qq, ai);
    let bi = b.aget(scratch.1, qq, br);
    let cond = b.ex("lt(hypot($ar - $br, $ai - $bi), 1e-6*(1 + hypot($ar, $ai)))", &[("ar", ar), ("ai", ai), ("br", br), ("bi", bi)]);
    b.link((cond, 0), (je, 0));
    b.link(bi, (je, 2));
    let all = b.ex(&format!("1 - eq($k, {keep})"), &[("k", (je, 2))]);
    b.link((all, 0), (pe, 0));
    b.link((je, 1), (pe, 1));
    let res = b.ex(
        &format!("set $period = select(lt($k, {keep}), $k + 1, 0)\nset $ly = $l/{}\neq($t, {})", num((keep * 2) as f64), 2 * keep),
        &[("k", (pe, 1)), ("l", (tend, 4)), ("t", (tend, 6))],
    );
    b.link((res, 0), (oe, 4));
    let (ly, per) = (b.o(res, "ly"), b.o(res, "period"));
    b.link(ly, (oe, 5));
    b.link(per, (oe, 6));
    b.link((pe, 0), (oe, 7));
    ((oe, 4), (oe, 6), (oe, 5), (oe, 7))
}
fn bifurcation(b: &mut B, s: &Settings) {
    let n = s.resolution.min(220);
    let keep = s.bifurcation_samples;
    let (sz, tz, rz) = (b.k((n * n * 8) as f64), b.k((2 * keep) as f64), b.k((n * n * keep) as f64));
    let a1 = b.anew("tr", tz, None);
    let a2 = b.anew("ti", tz, Some(a1));
    let a3 = b.anew("sheet", sz, Some(a2));
    let nsq = b.k((n * n) as f64);
    let a4 = b.anew("sheetlen", nsq, Some(a3));
    let a5 = b.anew("rzr", rz, Some(a4));
    let a6 = b.anew("rzi", rz, Some(a5));
    let a7 = b.anew("gperiod", nsq, Some(a6));
    let a8 = b.anew("gly", nsq, Some(a7));
    let mut arrays = b.anew("gok", nsq, Some(a8));
    // Column arrays keep every cross-iteration write at the parameter's own index.
    // Orbit scratch is private; sorting and mesh indices are assembled afterwards.
    for j in 0..keep {
        arrays = b.anew(&format!("tailr{j}"), nsq, Some(arrays));
        arrays = b.anew(&format!("taili{j}"), nsq, Some(arrays));
    }
    let coordinates = format!("set $x = mod($i, {n})\nset $y = floor($i/{n})\nset $cr = {} + ({} - {})*$x/{}\nset $ci = {} + ({} - {})*$y/{}\n0", num(s.bounds[0]), num(s.bounds[1]), num(s.bounds[0]), num((n - 1) as f64), num(s.bounds[2]), num(s.bounds[3]), num(s.bounds[2]), num((n - 1) as f64));
    let (ps, pe) = b.lp("orbit grid: after", nsq, &[arrays]);
    let pc = b.ex(&coordinates, &[("i", (ps, 0))]);
    let (pcr, pci) = (b.o(pc, "cr"), b.o(pc, "ci"));
    let (pr, pi, alive) = bif_burn(b, "grid", pcr, pci, s.steps);
    let (bounded_start, bounded_end) = b.iff("bounded grid orbit: after", alive, &[(ps, 1)]);
    let scratch_r = b.anew("prtr", tz, Some((bounded_start, 0)));
    let scratch_i = b.anew("prti", tz, Some(scratch_r));
    let (ok, period, lyap, after) = bif_orbit(b, "pre", pcr, pci, s.steps, keep, scratch_i, Some((pr, pi, alive)), ("prtr", "prti"));
    let w = b.aset("gperiod", (ps, 0), period, after);
    let w = b.aset("gly", (ps, 0), lyap, w);
    let mut w = b.aset("gok", (ps, 0), ok, w);
    let (copy_start, copy_end) = b.iff("store live tail: after", ok, &[w]);
    w = (copy_start, 0);
    for j in 0..keep {
        let index = b.k((keep + j) as f64);
        let r = b.aget("prtr", index, w);
        let i = b.aget("prti", index, r);
        w = b.aset(&format!("tailr{j}"), (ps, 0), r, i);
        w = b.aset(&format!("taili{j}"), (ps, 0), i, w);
    }
    b.link(w, (copy_end, 0));
    w = (copy_end, 0);
    b.link(w, (bounded_end, 0));
    w = (bounded_end, 0);
    let done = b.ex("set $gate = $after\n0", &[("after", w)]);
    b.link((done, 0), (pe, 1));
    let zero = b.k(0.);
    let (gs, ge) = b.lp("params: rows, after", nsq, &[zero, (pe, 0)]);
    let c = b.ex(
        &format!("set $x = mod($i, {n})\nset $y = floor($i/{n})\nset $cr = {} + ({} - {})*$x/{}\nset $ci = {} + ({} - {})*$y/{}\n0", num(s.bounds[0]), num(s.bounds[1]), num(s.bounds[0]), num((n - 1) as f64), num(s.bounds[2]), num(s.bounds[3]), num(s.bounds[2]), num((n - 1) as f64)),
        &[("i", (gs, 0))],
    );
    let (cr, ci) = (b.o(c, "cr"), b.o(c, "ci"));
    let ok = b.aget("gok", (gs, 0), (gs, 2));
    let period = b.aget("gperiod", (gs, 0), ok);
    let lyap = b.aget("gly", (gs, 0), period);
    let after = lyap;
    let (ks, ke) = b.iff("found: rows, after, period, lyap, i", ok, &[(gs, 1), after, period, lyap, (gs, 0)]);
    let cnt = b.ex(&format!("set $count = select(gt($p, 0), min($p, {keep}), {keep})\nset $sort = gt($p, 0)\n0"), &[("p", (ks, 2))]);
    let mut copied = (ks, 1);
    for j in 0..keep {
        let r = b.aget(&format!("tailr{j}"), (ks, 4), copied);
        let i = b.aget(&format!("taili{j}"), (ks, 4), r);
        let index = b.k((keep + j) as f64);
        copied = b.aset("tr", index, r, i);
        copied = b.aset("ti", index, i, copied);
    }
    // Stable insertion sort of tail[keep..keep+count] by angle (total order), when periodic.
    let (ss, se) = b.iff("sort: after", b.o(cnt, "sort"), &[copied]);
    let one = b.k(1.);
    let ilen = b.ex("max($c - 1, 0)", &[("c", b.o(cnt, "count"))]);
    let (is, ie) = b.lp("insert: after, c", (ilen, 0), &[(ss, 0), b.o(cnt, "count")]);
    let _ = one;
    let ip1 = b.ex("$k + 1", &[("k", (is, 0))]);
    let (ws, we) = b.lp("shift: j, after", (ip1, 0), &[(ip1, 0), (is, 1)]);
    let jx = b.ex(&format!("set $a = {keep} + $j\nset $p = $a - 1\n0"), &[("j", (ws, 1))]);
    let (ja, jp) = (b.o(jx, "a"), b.o(jx, "p"));
    let r1 = b.aget("tr", ja, (ws, 2));
    let i1 = b.aget("ti", ja, r1);
    let r0 = b.aget("tr", jp, i1);
    let i0 = b.aget("ti", jp, r0);
    let less = b.ex("totallt(atan2($i1, $r1), atan2($i0, $r0))", &[("i1", i1), ("r1", r1), ("i0", i0), ("r0", r0)]);
    let (xs, xe) = b.iff("swap: after", (less, 0), &[i0]);
    let w1 = b.aset("tr", ja, r0, (xs, 0));
    let w2 = b.aset("ti", ja, i0, w1);
    let w3 = b.aset("tr", jp, r1, w2);
    let w4 = b.aset("ti", jp, i1, w3);
    b.link(w4, (xe, 0));
    b.link((less, 0), (we, 0));
    let jn = b.ex("$j - 1", &[("j", (ws, 1))]);
    b.link((jn, 0), (we, 1));
    b.link((xe, 0), (we, 2));
    b.link((we, 1), (ie, 1));
    b.link((ie, 0), (se, 0));
    // Emit the first `count` tail values (and remember sheets for low periods).
    let (es, ee) = b.lp("emit: rows, after", b.o(cnt, "count"), &[(ks, 0), (se, 0)]);
    let ix = b.ex(&format!("{keep} + $j"), &[("j", (es, 0))]);
    let zr = b.aget("tr", (ix, 0), (es, 2));
    let zi = b.aget("ti", (ix, 0), zr);
    let f = b.ex(
        "set $m = hypot($zr, $zi)\nset $ph = atan2($zi, $zr)\nset $frac = $j/$c\nset $st = select(gt($p, 0), 10, select(gt($ly, 0), 11, 12))\nset $sheet = gt($p, 0)*le($p, 8)\n0",
        &[("zr", zr), ("zi", zi), ("j", (es, 0)), ("c", b.o(cnt, "count")), ("p", (ks, 2)), ("ly", (ks, 3))],
    );
    let (shs, she) = b.iff("sheet: after", b.o(f, "sheet"), &[zi]);
    let len = b.aget("sheetlen", (ks, 4), (shs, 0));
    let slot = b.ex("$i*8 + $l", &[("i", (ks, 4)), ("l", len)]);
    let w5 = b.aset("sheet", (slot, 0), (es, 1), len);
    let l2 = b.ex("$l + 1", &[("l", len)]);
    let w6 = b.aset("sheetlen", (ks, 4), (l2, 0), w5);
    b.link(w6, (she, 0));
    let em = b.emit([Some(cr), Some(ci), Some(zr), Some(zi), Some(b.o(f, "m")), Some(b.o(f, "ph")), Some((ks, 2)), Some(b.o(f, "frac")), Some((ks, 3)), Some(zr)], b.o(f, "st"), Some((she, 0)), false);
    let w7 = b.aset("rzr", (es, 1), zr, em);
    let w8 = b.aset("rzi", (es, 1), zi, w7);
    let rn = b.ex("$r + 1", &[("r", (es, 1))]);
    b.link((rn, 0), (ee, 1));
    b.link(w8, (ee, 2));
    b.link((ee, 0), (ke, 0));
    b.link((ee, 1), (ke, 1));
    b.link((ke, 0), (ge, 1));
    b.link((ke, 1), (ge, 2));
    // Faces between neighbouring parameters' matching low-period branches.
    let m = n - 1;
    let fc = b.k((m * m) as f64);
    let (fs, fe) = b.lp("joins: after", fc, &[(ge, 1)]);
    let q = b.ex(&format!("set $x = mod($i, {m})\nset $y = floor($i/{m})\nset $c0 = $y*{n} + $x\nset $c1 = $c0 + 1\nset $c2 = $c0 + {n}\nset $c3 = $c2 + 1\n0"), &[("i", (fs, 0))]);
    let lens: Vec<P> = (0..4).map(|k| b.aget("sheetlen", b.o(q, &format!("c{k}")), (fs, 1))).collect();
    let same = b.ex("set $n = $l0\ngt($l0, 0)*eq($l1, $l0)*eq($l2, $l0)*eq($l3, $l0)", &[("l0", lens[0]), ("l1", lens[1]), ("l2", lens[2]), ("l3", lens[3])]);
    let (as_, ae) = b.iff("sheets: after", (same, 0), &[(fs, 1)]);
    let (bs, be) = b.lp("branches: after", b.o(same, "n"), &[(as_, 0)]);
    let mut ids = vec![];
    let mut aft = (bs, 1);
    for k in 0..4 {
        let slot = b.ex("$c*8 + $k", &[("c", b.o(q, &format!("c{k}"))), ("k", (bs, 0))]);
        let id = b.aget("sheet", (slot, 0), aft);
        aft = id;
        ids.push(id);
    }
    let mut zs = vec![];
    for id in &ids {
        let zr = b.aget("rzr", *id, aft);
        let zi = b.aget("rzi", *id, zr);
        aft = zi;
        zs.push((zr, zi));
    }
    let close = b.ex(
        "set $a = lt(hypot($r0 - $r1, $i0 - $i1), 0.3)*lt(hypot($r0 - $r2, $i0 - $i2), 0.3)*lt(hypot($r1 - $r3, $i1 - $i3), 0.3)*lt(hypot($r2 - $r3, $i2 - $i3), 0.3)\n$a",
        &[("r0", zs[0].0), ("i0", zs[0].1), ("r1", zs[1].0), ("i1", zs[1].1), ("r2", zs[2].0), ("i2", zs[2].1), ("r3", zs[3].0), ("i3", zs[3].1)],
    );
    let (cs, ce) = b.iff("join: after", (close, 0), &[aft]);
    let f1 = b.face([ids[0], ids[1], ids[2]], (cs, 0));
    let f2 = b.face([ids[1], ids[3], ids[2]], f1);
    b.link(f2, (ce, 0));
    b.link((ce, 0), (be, 1));
    b.link((be, 0), (ae, 0));
    b.link((ae, 0), (fe, 1));
    // The real slice (when the view contains Im c = 0): orbit with twice the burn-in.
    if s.bounds[2] <= 0. && s.bounds[3] >= 0. {
        let rc = b.k((n * 5) as f64);
        let barrier = b.ex("set $gate = $after\n0", &[("after", (fe, 0))]);
        let (rs, re) = b.lp("slice: after", rc, &[(barrier, 0)]);
        let sr = b.anew("sr", tz, Some((rs, 1)));
        let si = b.anew("si", tz, Some(sr));
        let c = b.ex(&format!("set $cr = {} + ({} - {})*$x/{}\nset $ci = 0*$x\n0", num(s.bounds[0]), num(s.bounds[1]), num(s.bounds[0]), num((n * 5 - 1) as f64)), &[("x", (rs, 0))]);
        let (cr, ci) = (b.o(c, "cr"), b.o(c, "ci"));
        let (ok, period, lyap, after) = bif_orbit(b, "s", cr, ci, s.steps * 2, keep, si, None, ("sr", "si"));
        let (ks, ke) = b.iff("sliced: after, period, lyap", ok, &[after, period, lyap]);
        let cnt = b.ex(&format!("select(gt($p, 0), $p, {keep})"), &[("p", (ks, 1))]);
        let (es, ee) = b.lp("slicerows: after", (cnt, 0), &[(ks, 0)]);
        let ix = b.ex(&format!("{keep} + $j"), &[("j", (es, 0))]);
        let zr = b.aget("sr", (ix, 0), (es, 1));
        let zi = b.aget("si", (ix, 0), zr);
        let f = b.ex("set $m = hypot($zr, $zi)\nset $ph = atan2($zi, $zr)\n13", &[("zr", zr), ("zi", zi)]);
        let em = b.emit([Some(cr), None, Some(zr), Some(zi), Some(b.o(f, "m")), Some(b.o(f, "ph")), Some((ks, 1)), None, Some((ks, 2)), Some(zr)], (f, 0), Some(zi), false);
        b.link(em, (ee, 1));
        b.link((ee, 0), (ke, 0));
        let done = b.ex("set $gate = $after\n0", &[("after", (ke, 0))]);
        b.link((done, 0), (re, 1));
    }
}
