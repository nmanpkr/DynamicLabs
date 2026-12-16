//! Prove and split integer loop-carried streams, without recognizing source names.
//! Affine maps use wrapping arithmetic modulo 2^64. Bit maps use affine GF(2)
//! transformations, including xorshift. Unknown/dynamic recurrences remain serial.
use crate::nodes::{Graph, Node, Op};
use std::collections::{HashMap, HashSet};
type Pin = (u32, usize);

#[derive(Clone, Debug)]
pub enum Map {
    Affine { mul: u64, add: u64 },
    Bits { columns: Box<[u64; 64]>, bias: u64 },
}
impl Map {
    fn identity() -> Self { Self::Affine { mul: 1, add: 0 } }
    fn constant(v: u64) -> Self { Self::Affine { mul: 0, add: v } }
    fn constant_value(&self) -> Option<u64> {
        match self {
            Self::Affine { mul: 0, add } => Some(*add),
            Self::Bits { columns, bias } if columns.iter().all(|&v| v == 0) => Some(*bias),
            _ => None,
        }
    }
    fn bits(&self) -> Option<(Box<[u64; 64]>, u64)> {
        match self {
            Self::Affine { mul: 0, add } => Some((Box::new([0; 64]), *add)),
            Self::Affine { mul: 1, add: 0 } => Some((Box::new(std::array::from_fn(|i| 1 << i)), 0)),
            Self::Bits { columns, bias } => Some((columns.clone(), *bias)),
            _ => None,
        }
    }
    pub fn apply(&self, x: u64) -> u64 {
        match self {
            Self::Affine { mul, add } => x.wrapping_mul(*mul).wrapping_add(*add),
            Self::Bits { columns, bias } => {
                let (mut x, mut y) = (x, *bias);
                while x != 0 { y ^= columns[x.trailing_zeros() as usize]; x &= x - 1; }
                y
            }
        }
    }
    /// self(other(x)). No modular division, even when the multiplier is even.
    fn compose(&self, other: &Self) -> Option<Self> {
        if let (Self::Affine { mul: a, add: c }, Self::Affine { mul: b, add: d }) = (self, other) {
            return Some(Self::Affine { mul: a.wrapping_mul(*b), add: a.wrapping_mul(*d).wrapping_add(*c) });
        }
        let (columns, bias) = other.bits()?;
        self.bits()?;
        let zero = self.apply(0);
        Some(Self::Bits { columns: Box::new(std::array::from_fn(|i| self.apply(columns[i]) ^ zero)), bias: self.apply(bias) })
    }
    fn pow(&self, mut n: u64) -> Self {
        let (mut result, mut step) = (Self::identity(), self.clone());
        while n != 0 {
            if n & 1 != 0 { result = step.compose(&result).unwrap(); }
            n >>= 1;
            if n != 0 { step = step.compose(&step).unwrap(); }
        }
        result
    }
    /// Shared powers are built once per parallel region, not once per chunk.
    pub fn powers(&self, mut n: u64) -> Vec<Self> {
        let (mut result, mut step) = (vec![], self.clone());
        while n != 0 {
            result.push(step.clone());
            n >>= 1;
            if n != 0 { step = step.compose(&step).unwrap(); }
        }
        result
    }
    pub fn advance(powers: &[Self], mut seed: u64, mut n: u64) -> u64 {
        let mut bit = 0;
        while n != 0 {
            if n & 1 != 0 { seed = powers[bit].apply(seed); }
            n >>= 1;
            bit += 1;
        }
        seed
    }
    pub fn write_key(&self, key: &mut Vec<u64>) {
        match self {
            Self::Affine { mul, add } => key.extend([0, *mul, *add]),
            Self::Bits { columns, bias } => { key.extend([1, *bias]); key.extend(columns.iter().copied()); }
        }
    }
    fn integer_op(op: usize, a: Self, b: Self) -> Option<Self> {
        match op {
            0 | 1 => match (a, b) {
                (Self::Affine { mul: a, add: c }, Self::Affine { mul: b, add: d }) => Some(if op == 0 {
                    Self::Affine { mul: a.wrapping_add(b), add: c.wrapping_add(d) }
                } else { Self::Affine { mul: a.wrapping_sub(b), add: c.wrapping_sub(d) } }),
                _ => None,
            },
            2 => {
                let (map, scale) = if let Some(k) = b.constant_value() { (a, k) } else { (b, a.constant_value()?) };
                match map { Self::Affine { mul, add } => Some(Self::Affine { mul: mul.wrapping_mul(scale), add: add.wrapping_mul(scale) }), _ => None }
            }
            3 => {
                let ((a, c), (b, d)) = (a.bits()?, b.bits()?);
                Some(Self::Bits { columns: Box::new(std::array::from_fn(|i| a[i] ^ b[i])), bias: c ^ d })
            }
            4 | 5 => {
                let shift = (b.constant_value()? & 63) as u32;
                let (columns, bias) = a.bits()?;
                let shift_word = |x: u64| if op == 4 { x << shift } else { x >> shift };
                Some(Self::Bits { columns: Box::new(std::array::from_fn(|i| shift_word(columns[i]))), bias: shift_word(bias) })
            }
            6 | 7 => {
                let (map, mask) = if let Some(k) = b.constant_value() { (a, k) } else { (b, a.constant_value()?) };
                let (columns, bias) = map.bits()?;
                Some(Self::Bits {
                    columns: Box::new(std::array::from_fn(|i| columns[i] & if op == 6 { mask } else { !mask })),
                    bias: if op == 6 { bias & mask } else { bias | mask },
                })
            }
            _ => None,
        }
    }
}

struct Proof<'a> {
    g: &'a Graph,
    memo: HashMap<(Pin, Pin), Map>,
    active: HashSet<(Pin, Pin)>,
    budget: usize,
}
impl Proof<'_> {
    fn input(&self, node: u32, port: usize) -> Option<Pin> {
        self.g.links.iter().find(|l| l.to == (node, port)).map(|l| l.from)
    }
    fn pin(&mut self, pin: Pin, root: Pin, depth: usize) -> Option<Map> {
        if pin == root { return Some(Map::identity()); }
        if let Some(map) = self.memo.get(&(pin, root)) { return Some(map.clone()); }
        if depth > 128 || self.budget == 0 || !self.active.insert((pin, root)) { return None; }
        self.budget -= 1;
        let result = self.node(pin, root, depth);
        self.active.remove(&(pin, root));
        if let Some(map) = &result { self.memo.insert((pin, root), map.clone()); }
        result
    }
    fn node(&mut self, pin: Pin, root: Pin, depth: usize) -> Option<Map> {
        let n = self.g.node(pin.0)?;
        match n.op {
            Op::IntConst if pin.1 == 0 => Some(Map::constant(n.text.trim().parse().ok()?)),
            Op::Reroute if pin.1 == 0 => self.pin(self.input(n.id, 0)?, root, depth + 1),
            Op::IntOp if pin.1 == 0 => {
                let op = n.param(0).round().clamp(0., 10.) as usize;
                let a = self.pin(self.input(n.id, 0)?, root, depth + 1)?;
                let b = self.pin(self.input(n.id, 1)?, root, depth + 1)?;
                Map::integer_op(op, a, b)
            }
            Op::LoopEnd => {
                let start = self.g.loop_start(n)?;
                if pin.1 >= start.loop_decl().1.len() || self.input(n.id, 0).is_some() { return None; }
                let count_pin = self.input(start.id, 0)?;
                let count = self.g.node(count_pin.0)?;
                if count_pin.1 != 0 || count.op != Op::Constant { return None; }
                let count = count.param(0);
                if !count.is_finite() || !(0.0..=1_000_000.0).contains(&count) { return None; }
                let local = (start.id, pin.1 + 1);
                let next = self.input(n.id, pin.1 + 1).unwrap_or(local);
                let step = self.pin(next, local, depth + 1)?;
                let initial = self.pin(self.input(start.id, pin.1 + 1)?, root, depth + 1)?;
                step.pow(count.ceil() as u64).compose(&initial)
            }
            _ => None,
        }
    }
}

/// Only the sole carried value may cross outer iterations. Callers additionally prove
/// that the region has no memory, outer early exit, triangle output or Time reads.
pub fn prove(g: &Graph, start: &Node, end: &Node) -> Option<Map> {
    if start.loop_decl().1.len() != 1 { return None; }
    let mut proof = Proof { g, memo: HashMap::new(), active: HashSet::new(), budget: 50_000 };
    let root = (start.id, 1);
    let next = proof.input(end.id, 1).unwrap_or(root);
    proof.pin(next, root, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{program, programs::B};

    fn xor_step() -> Map {
        let mut state = Map::identity();
        for (op, shift) in [(4, 13), (5, 7), (4, 17)] {
            let shifted = Map::integer_op(op, state.clone(), Map::constant(shift)).unwrap();
            state = Map::integer_op(3, state, shifted).unwrap();
        }
        state
    }
    #[test]
    fn jump_ahead_matches_wrapping_and_bitwise_iteration() {
        let xor = xor_step();
        let biased = Map::integer_op(3, xor.clone(), Map::constant(0xa5a5_1234_fedc_9876)).unwrap();
        let masked = Map::integer_op(6, biased.clone(), Map::constant(0xffff_ffff_0000_ffff)).unwrap();
        let masked = Map::integer_op(7, masked, Map::constant(0x0000_1234_0000_0000)).unwrap();
        let mut maps = vec![xor, biased.clone(), masked.clone()];
        for (mul, add) in [(0, 0), (0, u64::MAX), (1, 0), (1, 1), (2, 7), (6364136223846793005, 1), (u64::MAX, u64::MAX)] {
            maps.push(Map::Affine { mul, add });
        }
        for map in maps {
            for seed in [0, 1, 7, 1 << 63, u64::MAX] {
                for n in [0, 1, 2, 7, 64, 257, 4099] {
                    let mut serial = seed;
                    for _ in 0..n { serial = map.apply(serial); }
                    assert_eq!(Map::advance(&map.powers(n), seed, n), serial);
                    assert_eq!(map.pow(n).apply(seed), serial);
                }
                let (a, b) = ((1u64 << 40) + 19, (1u64 << 39) + 3);
                let powers = map.powers(a + b);
                assert_eq!(Map::advance(&powers, seed, a + b), Map::advance(&powers, Map::advance(&powers, seed, a), b));
            }
        }
        let mut seed = 0x2545_F491_4F6C_DD1D;
        let step = xor_step();
        for _ in 0..1000 {
            let mut expected = seed;
            expected ^= expected << 13; expected ^= expected >> 7; expected ^= expected << 17;
            assert_eq!(step.apply(seed), expected);
            let with_bias = expected ^ 0xa5a5_1234_fedc_9876;
            assert_eq!(biased.apply(seed), with_bias);
            assert_eq!(masked.apply(seed), (with_bias & 0xffff_ffff_0000_ffff) | 0x0000_1234_0000_0000);
            seed = expected;
        }
    }

    fn packet(b: &mut B, state: (u32, usize), k: (u32, usize)) {
        let hi = b.bits(state, 32);
        let mask = b.int(0xffff_ffff);
        let low = b.iop(6., state, mask);
        let low = b.i2f(low);
        let status = b.k(7.);
        b.emit([Some(hi), Some(low), Some(k), None, None, None, None, None, None, None], status, None, false);
    }
    fn graph(xor: bool, count: usize, draws: usize, seed: u64) -> Graph {
        let mut b = B::default();
        let count = b.k(count as f64);
        let seed = b.int(seed);
        let (start, end) = b.lp("points: state", count, &[seed]);
        let depth = b.k(draws as f64);
        let (inner, inner_end) = b.lp("draws: state", depth, &[(start, 1)]);
        let next = if xor { b.xorshift((inner, 1)) } else { b.lcg((inner, 1)) };
        b.link(next, (inner_end, 1));
        b.link((inner_end, 0), (end, 1));
        // Filter points while advancing the stream for every input iteration.
        let keep = b.ex("lt(mod($k, 3), 1)", &[("k", (start, 0))]);
        let (inside, _) = b.iff("keep: k", (keep, 0), &[(start, 0)]);
        packet(&mut b, (inner_end, 0), (inside, 0));
        // Observable final carried state and iteration count, after the parallel region.
        packet(&mut b, (end, 0), (end, 1));
        b.node(Op::Output, "", &[]);
        b.g
    }
    fn same(a: &crate::math::Dataset, b: &crate::math::Dataset) {
        assert_eq!(a.rows.len(), b.rows.len());
        assert_eq!(a.faces, b.faces);
        for (a, b) in a.rows.iter().zip(&b.rows) {
            assert_eq!(a.fields.map(f64::to_bits), b.fields.map(f64::to_bits));
            assert_eq!(a.status, b.status);
        }
    }
    #[test]
    fn split_vm_and_jit_equal_serial_with_filters_and_final_state() {
        for xor in [false, true] {
            for (count, draws, seed) in [(0, 3, 0), (1, 0, 7), (2, 1, u64::MAX), (257, 3, 1), (4099, 24, 0x2545_F491_4F6C_DD1D)] {
                let g = graph(xor, count, draws, seed);
                g.validate().unwrap();
                let p = program::compile(&g).unwrap();
                assert!(p.par.iter().any(|p| p.stream.is_some()), "stream was not split: xor={xor}, count={count}, draws={draws}");
                let mut serial = p.clone();
                serial.par.clear();
                let expected = serial.vm(None).unwrap();
                assert_eq!(expected.rows.len(), count.div_ceil(3) + 1);
                let step = if xor { xor_step() } else { Map::Affine { mul: 6364136223846793005, add: 1 } };
                let final_seed = step.pow((count * draws) as u64).apply(seed);
                let tail = expected.rows.last().unwrap();
                assert_eq!((tail.fields[0] as u64) << 32 | tail.fields[1] as u64, final_seed);
                assert_eq!(tail.fields[2], count as f64);
                let jit = crate::jit::prepared(&p).unwrap();
                for threads in [1, 2, 4] {
                    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
                    pool.install(|| {
                        same(&expected, &p.vm(None).unwrap());
                        same(&expected, &jit.run(&p).unwrap());
                    });
                }
            }
        }
    }

    #[test]
    fn dynamic_draws_early_exit_and_extra_carried_state_stay_serial() {
        let g = graph(false, 257, 3, 7);
        let mut dynamic = g.clone();
        let outer = dynamic.nodes.iter().find(|n| n.op == Op::LoopStart && n.text == "points: state").unwrap().id;
        let inner = dynamic.nodes.iter().find(|n| n.op == Op::LoopStart && n.text == "draws: state").unwrap().id;
        dynamic.links.iter_mut().find(|l| l.to == (inner, 0)).unwrap().from = (outer, 0);
        assert!(program::compile(&dynamic).unwrap().par.is_empty());
        let mut early = g.clone();
        let end = early.nodes.iter().find(|n| n.op == Op::LoopEnd && n.text == "points: state").unwrap().id;
        let count = early.links.iter().find(|l| l.to == (outer, 0)).unwrap().from;
        early.connect(count, (end, 0)).unwrap();
        assert!(program::compile(&early).unwrap().par.is_empty());
        let mut inner_exit = g.clone();
        let inner_end = inner_exit.nodes.iter().find(|n| n.op == Op::LoopEnd && n.text == "draws: state").unwrap().id;
        inner_exit.connect(count, (inner_end, 0)).unwrap();
        assert!(program::compile(&inner_exit).unwrap().par.is_empty());
        let mut memory = g.clone();
        let array = memory.add(Op::ArrayNew, [0.; 2]);
        memory.connect((outer, 0), (array, 0)).unwrap();
        assert!(program::compile(&memory).unwrap().par.is_empty());
        let mut nonlinear = g.clone();
        let square = nonlinear.add(Op::IntOp, [0.; 2]);
        nonlinear.nodes.last_mut().unwrap().params[0] = 2.;
        nonlinear.connect((outer, 1), (square, 0)).unwrap();
        nonlinear.connect((outer, 1), (square, 1)).unwrap();
        nonlinear.connect((square, 0), (end, 1)).unwrap();
        assert!(program::compile(&nonlinear).unwrap().par.is_empty());
        let mut extra = g;
        for node in &mut extra.nodes {
            if node.text == "points: state" { node.text = "points: state, other".into(); }
        }
        assert!(program::compile(&extra).unwrap().par.is_empty());
        assert!(Map::integer_op(2, Map::identity(), Map::identity()).is_none());
    }
    #[test]
    fn all_chaos_sources_split_but_bounded_hypercube_stays_serial() {
        use crate::math::{Settings, Source};
        for source in [Source::SierpinskiTriangle, Source::SierpinskiCarpet, Source::Vicsek, Source::CantorDust, Source::KochSnowflake] {
            let s = Settings { source, ..Default::default() };
            let p = program::compile(&crate::programs::build(&s).unwrap()).unwrap();
            assert_eq!(p.par.iter().filter(|p| p.stream.is_some()).count(), 1, "{source:?}");
        }
        for source in [Source::Mandelbrot, Source::Julia] {
            let s = Settings { source, hyper: 4, ..Default::default() };
            let p = program::compile(&crate::programs::build(&s).unwrap()).unwrap();
            assert!(p.par.is_empty());
        }
    }
}
