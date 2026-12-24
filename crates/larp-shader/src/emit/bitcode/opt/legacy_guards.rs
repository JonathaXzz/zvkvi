//! Which guards of a legacy product the program can need.
//!
//! The console multiplies with `0 x anything = 0`. The host's multiply differs only
//! where a zero meets an infinity or a NaN, so each product is lowered with a compare
//! of both factors and a select: four host instructions for one of the console's, in
//! nearly every multiply of every program.
//!
//! This pass follows where an infinity or a NaN can come from *inside* the program: a
//! reciprocal, a reciprocal square root or a logarithm of a value that may be zero, a
//! root of one that may be negative, a power of two past the greatest number, a
//! constant, the difference of two infinities. The state ([`Facts`]: that, the sign, the
//! size, the limits) goes through every operation, join and loop, through the tests a
//! value is behind, through memory the threads of a group share, and through the bits of
//! a value read as an integer. A factor's compare goes away only where the *other* factor
//! cannot be one of those, or where the factor itself cannot be zero.
//!
//! What a program reads from a resource, and sums and products of ordinary size, are
//! taken as finite, and a number that is not zero as one whose reciprocal is of ordinary
//! size once it is multiplied by what it divides.
//!
//! A product that loses its guard stays a product of its own ([`Bin::ExactMul`]): the
//! console rounds it before anything is added to it, and `a * b - a * b` fused gives a
//! small negative number where the console gives zero, whose root is a NaN. Where the
//! sign of a zero can matter, the product gets `+ 0.0`, which makes `-0` the console's
//! `+0`.
//!
//! This is stricter than `FAST_MUL_LEGACY` (`may_be_non_finite`), which looks at the
//! last few operations only and takes the product of an infinity as finite: on Radeon
//! that form left solid black patches in the light (`emit::amd_strict_fp`).
//!
//! `legacy_guards/tests.rs` runs random programs with the pass and without it.

use super::{Bin, Cast, Module, Op, Term, TypeDef, V, for_each_operand, pred};
use std::collections::{HashMap, HashSet};

const PINF: u8 = 1;
const NINF: u8 = 2;
const NAN: u8 = 4;
/// No lower limit is known for the magnitude: it may be zero.
const NONE: i16 = i16::MIN;
/// The least exponent of a normal number.
const LEAST: i16 = -126;
/// The magnitude of a value of ordinary size is below `2^ORDINARY`, and above its
/// reciprocal unless it is zero.
const ORDINARY: i16 = 31;
/// The greatest power of two a product may reach by the limits of its factors before it
/// counts as one that may overflow.
const MOST: i16 = 100;

/// What is known of a value in every run, whatever the program reads.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Facts {
    /// The infinities and NaN it may be ([`PINF`], [`NINF`], [`NAN`]).
    wild: u8,
    /// Never below zero (a NaN aside).
    ge0: bool,
    /// Never above zero (a NaN aside).
    le0: bool,
    /// It may be a zero with a sign (`-0`).
    minus: bool,
    /// Its magnitude is at least `2^low` (a NaN aside), or [`NONE`].
    low: i16,
    /// It may go up to `2^up`, and down to `-2^down` (0: no further than ordinary size).
    up: i16,
    down: i16,
    /// The least and the greatest number it can be, where a limit is known (an infinity:
    /// none is). An infinity or a NaN it may be is told by `wild` alone.
    lo: f32,
    hi: f32,
}

const NO_LO: f32 = f32::NEG_INFINITY;
const NO_HI: f32 = f32::INFINITY;

impl Facts {
    /// The best there is, which a join starts from.
    const TOP: Self = Self {
        wild: 0,
        ge0: true,
        le0: true,
        minus: false,
        low: 127,
        up: 0,
        down: 0,
        lo: f32::INFINITY,
        hi: f32::NEG_INFINITY,
    };
    /// A number of either sign and ordinary size, zero too.
    const PLAIN: Self = Self {
        wild: 0,
        ge0: false,
        le0: false,
        minus: true,
        low: NONE,
        up: 0,
        down: 0,
        lo: NO_LO,
        hi: NO_HI,
    };

    fn of(x: f32) -> Self {
        let exp = ((x.to_bits() >> 23) & 0xff) as i16 - 127;
        // (A power of two is its own limit.)
        let top = size(exp + i16::from(x.to_bits() & 0x7f_ffff != 0));
        Self {
            wild: if x.is_nan() {
                NAN
            } else if x == f32::INFINITY {
                PINF
            } else if x == f32::NEG_INFINITY {
                NINF
            } else {
                0
            },
            ge0: !x.is_nan() && x >= 0.0,
            le0: !x.is_nan() && x <= 0.0,
            minus: x.to_bits() == 0x8000_0000,
            low: if x.is_nan() || exp < LEAST { NONE } else { exp.min(127) },
            up: if x > 0.0 { top } else { 0 },
            down: if x < 0.0 { top } else { 0 },
            lo: if x.is_nan() { f32::INFINITY } else if x.is_subnormal() { x.min(0.0) } else { x },
            hi: if x.is_nan() { f32::NEG_INFINITY } else if x.is_subnormal() { x.max(0.0) } else { x },
        }
    }

    /// With the limits `lo` and `hi` of the numbers it can be, and what they say of its
    /// sign.
    fn within(self, lo: f32, hi: f32) -> Self {
        let (lo, hi) = (if lo.is_nan() { NO_LO } else { lo }, if hi.is_nan() { NO_HI } else { hi });
        // (One too small to be told from zero is taken as zero.)
        let lo = if lo > 0.0 && !lo.is_normal() && lo.is_finite() { 0.0 } else { lo };
        let hi = if hi < 0.0 && !hi.is_normal() && hi.is_finite() { 0.0 } else { hi };
        // (The limits are those of the numbers: an infinity it may be has its own sign.)
        let ge0 = self.ge0 || lo >= 0.0 && self.wild & NINF == 0;
        let le0 = self.le0 || hi <= 0.0 && self.wild & PINF == 0;
        let least = if lo > 0.0 { Self::of(lo).low } else if hi < 0.0 { Self::of(hi).low } else { NONE };
        Self {
            ge0,
            le0,
            low: self.low.max(least),
            up: if le0 { 0 } else { self.up },
            down: if ge0 { 0 } else { self.down },
            lo: if ge0 { lo.max(0.0) } else { lo },
            hi: if le0 { hi.min(0.0) } else { hi },
            ..self
        }
    }

    fn top(self) -> i16 {
        self.up.max(self.down)
    }

    fn join(self, o: Self) -> Self {
        Self {
            wild: self.wild | o.wild,
            ge0: self.ge0 && o.ge0,
            le0: self.le0 && o.le0,
            minus: self.minus || o.minus,
            low: self.low.min(o.low),
            up: self.up.max(o.up),
            down: self.down.max(o.down),
            lo: self.lo.min(o.lo),
            hi: self.hi.max(o.hi),
        }
    }

    /// What two sets of limits say of one value.
    fn meet(self, o: Self) -> Self {
        Self {
            wild: self.wild & o.wild,
            ge0: self.ge0 || o.ge0,
            le0: self.le0 || o.le0,
            minus: self.minus && o.minus,
            low: self.low.max(o.low),
            up: self.up.min(o.up),
            down: self.down.min(o.down),
            lo: self.lo.max(o.lo),
            hi: self.hi.min(o.hi),
        }
    }

    fn zero(self) -> bool {
        self.low == NONE
    }

    /// Of a zero with the sign it can have, the infinities its reciprocal can be.
    fn over_zero(self) -> u8 {
        if !self.zero() {
            0
        } else if self.ge0 && !self.minus {
            PINF
        } else {
            PINF | NINF
        }
    }

    fn neg(self) -> Self {
        Self {
            wild: (self.wild & NAN)
                | if self.wild & PINF != 0 { NINF } else { 0 }
                | if self.wild & NINF != 0 { PINF } else { 0 },
            ge0: self.le0,
            le0: self.ge0,
            minus: self.zero(),
            low: self.low,
            up: self.down,
            down: self.up,
            lo: -self.hi,
            hi: -self.lo,
        }
    }

    fn abs(self) -> Self {
        Self {
            wild: (self.wild & NAN) | if self.wild & (PINF | NINF) != 0 { PINF } else { 0 },
            ge0: true,
            le0: false,
            minus: false,
            low: self.low,
            up: self.top(),
            down: 0,
            lo: if self.lo > 0.0 { self.lo } else if self.hi < 0.0 { -self.hi } else { 0.0 },
            hi: self.hi.max(-self.lo),
        }
    }

    /// `a * b`; `guarded`: the legacy form, where a zero gives zero.
    fn mul(a: Self, b: Self, guarded: bool) -> Self {
        let mut wild = (a.wild | b.wild) & NAN;
        for (x, y) in [(a, b), (b, a)] {
            if x.wild & PINF != 0 {
                wild |= if y.ge0 { 0 } else { NINF } | if y.le0 { 0 } else { PINF };
            }
            if x.wild & NINF != 0 {
                wild |= if y.ge0 { 0 } else { PINF } | if y.le0 { 0 } else { NINF };
            }
            if !guarded && x.wild & (PINF | NINF) != 0 && y.zero() {
                wild |= NAN;
            }
        }
        let ge0 = a.ge0 && b.ge0 || a.le0 && b.le0;
        let le0 = a.ge0 && b.le0 || a.le0 && b.ge0;
        let up = if le0 { 0 } else { (a.up + b.up).max(a.down + b.down) };
        let down = if ge0 { 0 } else { (a.up + b.down).max(a.down + b.up) };
        wild |= if up > MOST { PINF } else { 0 } | if down > MOST { NINF } else { 0 };
        let low = if a.zero() || b.zero() { NONE } else { a.low + b.low };
        Self {
            wild,
            ge0,
            le0,
            minus: !Self::plus(a, b),
            low: if low < LEAST { NONE } else { low.min(127) },
            up: up.min(127),
            down: down.min(127),
            lo: if ge0 { 0.0 } else { NO_LO },
            hi: if le0 { 0.0 } else { NO_HI },
        }
        .limited_by(a, b)
    }

    /// Neither is below zero, nor a zero with a sign: no more is their product.
    fn plus(a: Self, b: Self) -> bool {
        a.ge0 && b.ge0 && !a.minus && !b.minus
    }

    /// The product of `a` and `b` with the limits theirs give it.
    fn limited_by(self, a: Self, b: Self) -> Self {
        if a.hi < a.lo || b.hi < b.lo {
            return self;
        }
        // (Zero times a side with no limit is zero: no number is infinite.)
        let ends = [(a.lo, b.lo), (a.lo, b.hi), (a.hi, b.lo), (a.hi, b.hi)].map(|(x, y)| {
            let e = f64::from(x) * f64::from(y);
            if e.is_nan() { 0.0 } else { e }
        });
        // (Around the exact ones: a sum may still be fused with the product.)
        let lo = ends.into_iter().fold(f64::INFINITY, f64::min);
        let hi = ends.into_iter().fold(f64::NEG_INFINITY, f64::max);
        self.within(Self::under(lo), Self::over(hi))
    }

    /// The greatest `f32` that is not above `x`.
    fn under(x: f64) -> f32 {
        let y = x as f32;
        if f64::from(y) > x { y.next_down() } else { y }
    }

    /// The least `f32` that is not below `x`.
    fn over(x: f64) -> f32 {
        let y = x as f32;
        if f64::from(y) < x { y.next_up() } else { y }
    }

    fn square(a: Self) -> Self {
        Self::mul(a.abs(), a.abs(), true)
    }

    fn add(a: Self, b: Self) -> Self {
        Self::sum(a, b, a.lo + b.lo, a.hi + b.hi)
    }

    /// `a * b + c`, rounded once or twice.
    fn mad(a: Self, b: Self, c: Self, square: bool) -> Self {
        let (p, a, b) = if square { (Self::square(a), a.abs(), a.abs()) } else { (Self::mul(a, b, false), a, b) };
        if a.hi < a.lo || b.hi < b.lo {
            return Self::add(p, c);
        }
        let ends = [(a.lo, b.lo), (a.lo, b.hi), (a.hi, b.lo), (a.hi, b.hi)].map(|(x, y)| {
            let e = f64::from(x) * f64::from(y);
            if e.is_nan() { 0.0 } else { e }
        });
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for e in ends {
            lo = lo.min(Self::under(e + f64::from(c.lo))).min(Self::under(e) + c.lo);
            hi = hi.max(Self::over(e + f64::from(c.hi))).max(Self::over(e) + c.hi);
        }
        Self::sum(p, c, lo, hi)
    }

    /// `a + b`, known to be between `lo` and `hi`.
    fn sum(a: Self, b: Self, lo: f32, hi: f32) -> Self {
        let mut wild = a.wild | b.wild;
        if a.wild & PINF != 0 && b.wild & NINF != 0 || a.wild & NINF != 0 && b.wild & PINF != 0 {
            wild |= NAN;
        }
        let same = a.ge0 && b.ge0 || a.le0 && b.le0;
        Self {
            wild,
            ge0: a.ge0 && b.ge0,
            le0: a.le0 && b.le0,
            // (Two of opposite sign that come close can leave one too small to be told
            // from zero.)
            minus: a.minus && b.minus || !(a.ge0 && b.ge0),
            low: if same { a.low.max(b.low) } else { NONE },
            up: a.up.max(b.up),
            down: a.down.max(b.down),
            lo: NO_LO,
            hi: NO_HI,
        }
        .within(lo, hi)
    }

    /// `x` where it is not zero.
    fn nonzero(self) -> Self {
        Self { low: self.low.max(-ORDINARY), minus: false, ..self }
    }
}

/// Whether the call gives its operand as it is in some lane.
fn passed_on(name: &str) -> bool {
    ["dx.op.waveReadLaneFirst", "dx.op.waveReadLaneAt", "dx.op.quadReadLaneAt", "dx.op.quadOp"]
        .iter()
        .any(|p| name.starts_with(p))
}

/// Whether the call takes `-0` as it takes `+0`: what is read where, and tests.
fn sign_is_lost(name: &str) -> bool {
    [
        "dx.op.sample",
        "dx.op.textureLoad",
        "dx.op.textureGather",
        "dx.op.bufferLoad",
        "dx.op.rawBufferLoad",
        "dx.op.cbufferLoad",
        "dx.op.calculateLOD",
        "dx.op.getDimensions",
        "dx.op.isSpecialFloat",
        "dx.op.discard",
    ]
    .iter()
    .any(|p| name.starts_with(p))
}

/// A limit as [`Facts`] has them: 0 within ordinary size.
fn size(exp: i16) -> i16 {
    if exp > ORDINARY { exp.min(127) } else { 0 }
}

/// Bits that took part in integer code can be of either sign.
fn spread(wild: u8) -> u8 {
    if wild != 0 { PINF | NINF | NAN } else { 0 }
}

/// The logarithm (of base two) of what a program works with is below this.
const TALL: i16 = 40;

/// How often the state is computed before a limit that still moves is given up.
const ROUNDS: u32 = 8;

struct Guards<'a> {
    m: &'a Module,
    at: Vec<Facts>,
    /// What memory of the thread group (or a program's own variables) may hold.
    memory: Facts,
    /// The roots [`Module::keep_unit_vectors_finite`] held.
    unit: &'a HashSet<u32>,
    /// For the operations that can make an infinity or a NaN: the conditions they run
    /// under, and how those came out.
    taken: HashMap<u32, Vec<(V, bool)>>,
    /// Per sum, [`Self::away_from_zero`] ([`NONE`]: it may be zero).
    away: Vec<i16>,
}

struct Guarded {
    select: u32,
    a: V,
    b: V,
    product: V,
    /// Each compare, and whether it asks for `a` or `b` to be zero.
    asks: Vec<(V, bool, bool)>,
}

impl Guarded {
    /// The compares that can matter.
    fn needed(&self, g: &Guards) -> Vec<V> {
        let (fa, fb) = (g.facts(self.a), g.facts(self.b));
        let (on_a, on_b) = (fb.wild != 0 && fa.zero(), fa.wild != 0 && fb.zero());
        self.asks
            .iter()
            .filter(|&&(_, a, b)| a && on_a || b && on_b || !a && !b)
            .map(|&(v, ..)| v)
            .collect()
    }
}

/// Whether the pass runs: where the guards are written ([`crate::emit::amd_strict_fp`]),
/// unless `LARP_LEGACY_GUARDS` is `0`.
pub(super) fn wanted() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::emit::amd_strict_fp() && *ON.get_or_init(|| crate::emit::lower::env_switch_on("LARP_LEGACY_GUARDS"))
}

const UNARY: &str = "dx.op.unary.f32";
const IS_NAN: i64 = 8;
const IS_INF: i64 = 9;
const IS_FINITE: i64 = 10;
const ABS: i64 = 6;
const EXP: i64 = 21;
const LOG: i64 = 23;
const SQRT: i64 = 24;
const RSQRT: i64 = 25;
const MAX: u32 = 35;

impl Module {
    /// What operation `i` writes to memory.
    fn stored(&self, i: u32) -> Option<V> {
        match self.insts[i as usize].op {
            Op::Store(_, v) | Op::AtomicRmw(_, _, v) | Op::CmpXchg(_, _, v) => Some(v),
            _ => None,
        }
    }

    fn stored_values(&self) -> impl Iterator<Item = V> {
        self.blocks.iter().flat_map(|b| &b.body).filter_map(|&i| self.stored(i))
    }

    fn holds_f32(&self, v: V) -> bool {
        matches!(self.types[self.type_of(v).0 as usize], TypeDef::Float)
    }

    /// `x` of `x == 0`.
    fn tested_for_zero(&self, v: V) -> Option<V> {
        let &Op::Cmp(pred::OEQ, x, y) = self.op_of(v)? else {
            return None;
        };
        if self.f32_value(y) == Some(0.0) {
            Some(x)
        } else if self.f32_value(x) == Some(0.0) {
            Some(y)
        } else {
            None
        }
    }

    /// `v` without the changes of its sign: something that is zero where `v` is.
    fn magnitude_of(&self, mut v: V) -> V {
        while let Some(x) = self.negated_float(v).or_else(|| self.unary_arg(v, UNARY, ABS)) {
            v = x;
        }
        v
    }

    /// The compares a guard is made of.
    fn guard_atoms(&self, cond: V, out: &mut Vec<V>) {
        if let Some(&Op::Bin(Bin::Or, a, b)) = self.op_of(cond) {
            self.guard_atoms(a, out);
            self.guard_atoms(b, out);
        } else {
            out.push(cond);
        }
    }

    /// The legacy products whose guard asks for a zero factor: the select, its factors,
    /// the plain product, and the compares.
    fn guarded_products(&self) -> Vec<Guarded> {
        let mut out = Vec::new();
        for blk in &self.blocks {
            for &i in &blk.body {
                let Op::Select(cond, zero, p) = self.insts[i as usize].op else { continue };
                if self.f32_value(zero).map(f32::to_bits) != Some(0) {
                    continue;
                }
                let Some(&Op::Bin(Bin::Mul, a, b)) = self.op_of(p) else { continue };
                let mut atoms = Vec::new();
                self.guard_atoms(cond, &mut atoms);
                let (ma, mb) = (self.magnitude_of(a), self.magnitude_of(b));
                let asks: Vec<(V, bool, bool)> = atoms
                    .iter()
                    .map(|&v| {
                        let x = self.tested_for_zero(v).map(|x| self.magnitude_of(x));
                        (v, x == Some(ma), x == Some(mb))
                    })
                    .collect();
                if asks.iter().any(|&(_, a, b)| a || b) {
                    out.push(Guarded { select: i, a, b, product: p, asks });
                }
            }
        }
        out
    }

    /// Takes the compares out of the legacy products' guards that nothing the program
    /// computes can need. Returns whether one went.
    pub(super) fn drop_unneeded_guards(&mut self) -> bool {
        if self.blocks.is_empty() {
            return false;
        }
        let sites = self.guarded_products();
        if sites.is_empty() {
            return false;
        }
        let unit = self.keep_unit_vectors_finite(&sites);
        let g = Guards::new(self, &unit);
        let signs = g.signs_of_zero();
        // The selects that ask one compare, and those that go: their product, and whether
        // a zero it gives can have a sign that counts.
        let mut narrower: Vec<(u32, V)> = Vec::new();
        let mut freed: Vec<(u32, V, bool)> = Vec::new();
        for s in &sites {
            let (a, b) = (g.facts(s.a), g.facts(s.b));
            let signed = signs[s.select as usize] && !Facts::plus(a, b);
            match s.needed(&g).as_slice() {
                [] => freed.push((s.select, s.product, signed && (a.zero() || b.zero()))),
                // (Its zero would have a sign where the other factor is zero.)
                &[one] if s.asks.len() > 1 && !signed => narrower.push((s.select, one)),
                _ => {}
            }
        }
        let changed = !narrower.is_empty() || !freed.is_empty();
        for (i, cond) in narrower {
            if let Op::Select(c, ..) = &mut self.insts[i as usize].op {
                *c = cond;
            }
        }
        let zero = self.f32(0);
        let mut repl: Vec<Option<V>> = vec![None; self.insts.len()];
        for (select, product, signed) in freed {
            if let V::Inst(p) = product
                && let Op::Bin(op, ..) = &mut self.insts[p as usize].op
            {
                *op = Bin::ExactMul;
            }
            if signed {
                self.insts[select as usize].op = Op::Bin(Bin::ExactAdd, product, zero);
            } else {
                repl[select as usize] = Some(product);
            }
        }
        if repl.iter().any(Option::is_some) {
            for blk in &mut self.blocks {
                blk.body.retain(|&i| repl[i as usize].is_none());
            }
            self.rewrite_values(&repl);
        }
        changed
    }

    /// The products [`Self::drop_unneeded_guards`] adds `+ 0.0` to, in the one form
    /// Radeon's compiler keeps the addition of: it takes `x + 0.0` for `x` whatever the
    /// flags, but not a `precise` FMad of the two factors.
    pub(crate) fn keep_zero_sums(&mut self) {
        let mut uses: HashMap<u32, u32> = HashMap::new();
        let mut sums: Vec<(u32, u32, [V; 3])> = Vec::new();
        for blk in &self.blocks {
            for &i in &blk.body {
                if let Op::Bin(Bin::ExactAdd, V::Inst(p), zero) = self.insts[i as usize].op
                    && self.f32_value(zero).map(f32::to_bits) == Some(0)
                    && let Op::Bin(Bin::ExactMul, a, b) = self.insts[p as usize].op
                {
                    sums.push((i, p, [a, b, zero]));
                    uses.insert(p, 0);
                }
            }
        }
        if sums.is_empty() {
            return;
        }
        for blk in &self.blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Inst(p) = v
                        && let Some(n) = uses.get_mut(&p)
                    {
                        *n += 1;
                    }
                });
            }
        }
        for (i, p, args) in sums {
            let sum = self.float_call("dx.op.tertiary.f32", 46, &args);
            self.insts[i as usize].op = self.insts[sum as usize].op.clone();
            self.precise.insert(i);
            *uses.get_mut(&p).expect("counted") -= 1;
        }
        for blk in &mut self.blocks {
            blk.body.retain(|i| uses.get(i) != Some(&0));
        }
        if self.precise_md.is_none() {
            let one = self.i32(1);
            let one = self.md_value(one);
            self.precise_md = Some(self.md_node(vec![Some(one)]));
        }
    }

    fn float_call(&mut self, name: &str, code: u32, args: &[V]) -> u32 {
        let (float, int) = (self.float(), self.int(32));
        let mut params = vec![int];
        params.resize(1 + args.len(), float);
        let sig = self.func_ty(float, params);
        let V::Func(f) = self.function(name, sig, Some(super::Attr::ReadNone), false) else {
            unreachable!()
        };
        let code = self.i32(code);
        self.insts.push(super::Inst { ty: float, op: Op::Call(f, [&[code], args].concat()) });
        self.insts.len() as u32 - 1
    }

    /// The greatest the unsigned integer `v` can be.
    fn most_of_int(&self, v: V, depth: u32) -> u32 {
        if let Some((_, k)) = self.int_k(v) {
            return k as u32;
        }
        let Some(depth) = depth.checked_sub(1) else { return u32::MAX };
        let of = |v: V| self.most_of_int(v, depth);
        match self.op_of(v) {
            Some(&Op::Bin(Bin::And, a, b)) => of(a).min(of(b)),
            Some(&Op::Bin(Bin::LShr, a, k)) => match self.int_k(k) {
                Some((_, k)) if (0..32).contains(&k) => of(a) >> k,
                _ => of(a),
            },
            Some(&Op::Select(_, a, b)) => of(a).max(of(b)),
            Some(&Op::Cast(Cast::ZExt | Cast::Bitcast, a)) => match self.types[self.type_of(a).0 as usize] {
                TypeDef::Int(1) => 1,
                TypeDef::Int(n) if n <= 32 => of(a),
                _ => u32::MAX,
            },
            // A field of bits.
            Some(Op::Call(f, args)) if self.funcs[*f as usize].name == "dx.op.tertiary.i32" && self.int_value(args[0]) == Some(52) => {
                match self.int_k(args[1]) {
                    Some((_, w)) if w & 31 != 0 => (1u32 << (w & 31)) - 1,
                    _ => u32::MAX,
                }
            }
            _ => u32::MAX,
        }
    }

    /// The least and the greatest the signed integer `v` can be.
    fn int_range(&self, v: V, depth: u32) -> (i64, i64) {
        const ALL: (i64, i64) = (i32::MIN as i64, i32::MAX as i64);
        if let Some((_, k)) = self.int_k(v) {
            let k = i64::from(k as u32 as i32);
            return (k, k);
        }
        let Some(less) = depth.checked_sub(1) else { return ALL };
        if !matches!(self.types[self.type_of(v).0 as usize], TypeDef::Int(32)) {
            return ALL;
        }
        let of = |v: V| self.int_range(v, less);
        let fit = |(lo, hi): (i64, i64)| if lo >= ALL.0 && hi <= ALL.1 { (lo, hi) } else { ALL };
        let r = match self.op_of(v) {
            Some(&Op::Bin(Bin::Add, a, b)) => {
                let (a, b) = (of(a), of(b));
                fit((a.0 + b.0, a.1 + b.1))
            }
            Some(&Op::Bin(Bin::Sub, a, b)) => {
                let (a, b) = (of(a), of(b));
                fit((a.0 - b.1, a.1 - b.0))
            }
            Some(&Op::Select(_, a, b)) => {
                let (a, b) = (of(a), of(b));
                (a.0.min(b.0), a.1.max(b.1))
            }
            _ => ALL,
        };
        // (One with the top bit clear is as great as it is without a sign.)
        let most = i64::from(self.most_of_int(v, less));
        if r == ALL && most <= ALL.1 { (0, most) } else { r }
    }

    /// The floats `x` is made from, a few steps up.
    fn made_from(&self, x: V, depth: u32, out: &mut Vec<V>) {
        if out.len() >= 40 || out.contains(&x) || !matches!(x, V::Inst(_)) {
            return;
        }
        out.push(x);
        let Some(depth) = depth.checked_sub(1) else { return };
        if let Some(op) = self.op_of(x)
            && !matches!(op, Op::Phi(_) | Op::Load(_) | Op::Cmp(..))
        {
            for_each_operand(op, |v| self.made_from(v, depth, out));
        }
    }

    /// The values the condition `c` tests, without the changes of their sign.
    fn tested_by(&self, c: V, depth: u32, out: &mut Vec<V>) {
        let Some(depth) = depth.checked_sub(1) else { return };
        match self.op_of(c) {
            Some(&Op::Bin(Bin::And | Bin::Or, a, b)) => {
                self.tested_by(a, depth, out);
                self.tested_by(b, depth, out);
            }
            Some(&Op::Cmp(p, a, b)) if p < pred::EQ => {
                for v in [a, b] {
                    if matches!(v, V::Inst(_)) {
                        out.extend([v, self.magnitude_of(v)]);
                    }
                }
            }
            Some(Op::Call(f, args)) if self.funcs[*f as usize].name.starts_with("dx.op.isSpecialFloat") => out.push(args[1]),
            _ => {}
        }
    }

    /// `v`, or the float whose bits it is.
    fn float_of(&self, v: V) -> V {
        match self.op_of(v) {
            Some(&Op::Cast(Cast::Bitcast, x)) if self.holds_f32(x) => x,
            _ => v,
        }
    }

    /// The values `v` is the sum of the squares of.
    fn squares(&self, v: V, terms: &mut Vec<V>, depth: u32) -> bool {
        let Some(depth) = depth.checked_sub(1) else { return false };
        if let Some(k) = self.f32_value(v) {
            return k == 0.0;
        }
        match self.op_of(v) {
            Some(&Op::Bin(Bin::Mul, a, b)) if a == b && self.holds_f32(v) => {
                terms.push(self.magnitude_of(a));
                true
            }
            Some(&Op::Bin(Bin::Add, a, b)) if self.holds_f32(v) => {
                self.squares(a, terms, depth) && self.squares(b, terms, depth)
            }
            Some(Op::Call(f, args)) => {
                let name = self.funcs[*f as usize].name.as_str();
                match (name, args.first().and_then(|&c| self.int_value(c)), &args[1..]) {
                    ("dx.op.tertiary.f32", Some(46 | 47), &[a, b, c]) if a == b => {
                        terms.push(self.magnitude_of(a));
                        self.squares(c, terms, depth)
                    }
                    ("dx.op.dot2.f32" | "dx.op.dot3.f32" | "dx.op.dot4.f32", _, v) => {
                        let (a, b) = v.split_at(v.len() / 2);
                        terms.extend(a.iter().map(|&x| self.magnitude_of(x)));
                        a == b
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// `v` is zero where every one of `terms` is.
    fn zero_with(&self, v: V, sum: V, terms: &[V], depth: u32) -> bool {
        let v = self.magnitude_of(v);
        if v == sum || terms.contains(&v) {
            return true;
        }
        let Some(depth) = depth.checked_sub(1) else { return false };
        let of = |v: V| self.zero_with(v, sum, terms, depth);
        match self.op_of(v) {
            Some(&Op::Bin(Bin::Add | Bin::Sub, a, b)) if self.holds_f32(v) => of(a) && of(b),
            Some(&Op::Bin(Bin::Mul, a, b)) if self.holds_f32(v) => {
                self.f32_value(a).is_some_and(f32::is_finite) && of(b)
                    || self.f32_value(b).is_some_and(f32::is_finite) && of(a)
            }
            // (A legacy product: a zero gives zero whatever the other factor is.)
            Some(&Op::Select(c, zero, p)) if self.f32_value(zero) == Some(0.0) => {
                let Some(&Op::Bin(Bin::Mul, a, b)) = self.op_of(p) else { return false };
                let mut atoms = Vec::new();
                self.guard_atoms(c, &mut atoms);
                [a, b].into_iter().any(|x| {
                    let m = self.magnitude_of(x);
                    of(x) && atoms.iter().any(|&k| self.tested_for_zero(k).is_some_and(|y| self.magnitude_of(y) == m))
                })
            }
            _ => false,
        }
    }

    /// `v * rsqrt(dot(v, v))`: for a zero vector the root is infinite, and only the legacy
    /// product makes the result zero. With the sum of the squares held at the least normal
    /// number the root is finite, a zero vector still gives zero, and every other sum is
    /// what it was: neither the products nor what is made from them need a guard for it.
    ///
    /// Only where each use of the root is a legacy product (one of `guarded`) with something
    /// that is zero with the vector (its parts, their length). A plain product of a zero
    /// vector is a NaN on the console too, and the program goes on with that: `saturate(1 -
    /// NaN)` is zero, `saturate(1 - 0)` is not. A sum that may be a NaN would come out as a
    /// number too: the root of one stays as it is.
    ///
    /// Returns the roots it held.
    fn keep_unit_vectors_finite(&mut self, guarded: &[Guarded]) -> HashSet<u32> {
        let reached = self.reached();
        let mut users: Vec<Vec<u32>> = vec![Vec::new(); self.insts.len()];
        let mut branched = vec![false; self.insts.len()];
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &i in blk.phis.iter().chain(&blk.body) {
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Inst(u) = v {
                        users[u as usize].push(i);
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(u), ..)) = blk.term {
                branched[u as usize] = true;
            }
        }
        // Per product, the selects that ask for a factor of it to be zero, and for which.
        let mut asked: HashMap<u32, Vec<(u32, bool, bool)>> = HashMap::new();
        for g in guarded {
            if let V::Inst(p) = g.product {
                let (a, b) = g.asks.iter().fold((false, false), |(a, b), &(_, on_a, on_b)| (a || on_a, b || on_b));
                asked.entry(p).or_default().push((g.select, a, b));
            }
        }
        // Whether a zero in its first factor (else the second) makes product `p` zero wherever it is used.
        let zero_gives_zero = |p: u32, first: bool| {
            let selects = asked.get(&p).map_or(&[][..], |s| s);
            users[p as usize]
                .iter()
                .all(|u| selects.iter().any(|&(select, a, b)| select == *u && if first { a } else { b }))
        };
        let mut sites: Vec<(usize, u32, V)> = Vec::new();
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &r in &blk.body {
                let root = V::Inst(r);
                let Some(sum) = self.unary_arg(root, UNARY, RSQRT) else { continue };
                let mut terms = Vec::new();
                if branched[r as usize] || !self.squares(sum, &mut terms, 8) || terms.is_empty() {
                    continue;
                }
                let mut product = false;
                let fits = users[r as usize].iter().all(|&u| match self.insts[u as usize].op {
                    Op::Bin(Bin::Mul, x, y) => {
                        product = true;
                        let other = if x == root { y } else { x };
                        other != root && zero_gives_zero(u, other == x) && self.zero_with(other, sum, &terms, 4)
                    }
                    Op::Cmp(pred::OEQ, x, y) => {
                        self.f32_value(if x == root { y } else { x }) == Some(0.0)
                    }
                    _ => false,
                });
                if product && fits {
                    sites.push((b, r, sum));
                }
            }
        }
        // One vector is often made of others: with those held it may be no NaN either.
        let mut held = HashSet::new();
        while !sites.is_empty() {
            let g = Guards::new(self, &held);
            let (now, later): (Vec<_>, Vec<_>) = sites.into_iter().partition(|&(_, _, sum)| g.facts(sum).wild & NAN == 0);
            if now.is_empty() {
                break;
            }
            let least = self.f32(f32::MIN_POSITIVE.to_bits());
            for (b, r, sum) in now {
                let most = self.float_call("dx.op.binary.f32", MAX, &[sum, least]);
                if let Op::Call(_, args) = &mut self.insts[r as usize].op {
                    args[1] = V::Inst(most);
                }
                let body = &mut self.blocks[b].body;
                let at = body.iter().position(|&i| i == r).expect("in its block");
                body.insert(at, most);
                held.insert(r);
            }
            sites = later;
        }
        held
    }
}

impl<'a> Guards<'a> {
    fn new(m: &'a Module, unit: &'a HashSet<u32>) -> Self {
        let tree = m.dominator_tree();
        let mut g = Self {
            m,
            at: vec![Facts::TOP; m.insts.len()],
            memory: Facts::TOP,
            unit,
            taken: Self::taken(m, &tree),
            away: vec![NONE; m.insts.len()],
        };
        let order = tree.order;
        for &b in &order {
            for &i in &m.blocks[b].body {
                if let Some(low) = g.away_from_zero(i) {
                    g.away[i as usize] = low;
                }
            }
        }
        let mut round = 0;
        loop {
            let mut changed = false;
            for &b in &order {
                for &i in m.blocks[b].phis.iter().chain(&m.blocks[b].body) {
                    if let Some(v) = m.stored(i) {
                        let f = g.facts(v);
                        let all = g.memory.join(Facts { wild: spread(f.wild), up: f.top(), down: f.top(), ..Facts::PLAIN });
                        changed |= all != g.memory;
                        g.memory = all;
                        if matches!(m.insts[i as usize].op, Op::Store(..)) {
                            continue;
                        }
                    }
                    let old = g.at[i as usize];
                    let mut new = g.eval(i).join(old);
                    if round >= ROUNDS {
                        if new.low != old.low {
                            new.low = NONE;
                        }
                        if new.lo != old.lo {
                            new.lo = if new.ge0 { 0.0 } else { NO_LO };
                        }
                        if new.hi != old.hi {
                            new.hi = if new.le0 { 0.0 } else { NO_HI };
                        }
                    }
                    if new != old {
                        g.at[i as usize] = new;
                        changed = true;
                    }
                }
            }
            if !changed {
                return g;
            }
            round += 1;
        }
    }

    /// The conditions that hold where an operation runs that can make an infinity or a NaN,
    /// as far as they are about what it is made from.
    fn taken(m: &Module, tree: &super::Tree) -> HashMap<u32, Vec<(V, bool)>> {
        let mut own: Vec<Option<(V, bool)>> = vec![None; m.blocks.len()];
        for &b in &tree.order {
            if let &[p] = tree.preds[b].as_slice()
                && let Some(Term::CondBr(c, t, f)) = m.blocks[p].term
                && t != f
            {
                own[b] = Some((c, t == b));
            }
        }
        let mut out = HashMap::new();
        for &b in &tree.order {
            let mut above: Vec<(V, bool)> = Vec::new();
            let mut at = b;
            while above.len() < 24 {
                above.extend(own[at]);
                let up = tree.idom[at];
                if up == at || up == usize::MAX {
                    break;
                }
                at = up;
            }
            if above.is_empty() {
                continue;
            }
            for &i in &m.blocks[b].body {
                let x = match &m.insts[i as usize].op {
                    &Op::Bin(Bin::SDiv, _, x) if m.holds_f32(V::Inst(i)) => x,
                    Op::Call(f, args)
                        if m.funcs[*f as usize].name == UNARY
                            && matches!(m.int_value(args[0]), Some(EXP | LOG | SQRT | RSQRT)) =>
                    {
                        args[1]
                    }
                    _ => continue,
                };
                let mut of = Vec::new();
                m.made_from(x, 4, &mut of);
                let about = |c: V| {
                    let mut tested = Vec::new();
                    m.tested_by(c, 4, &mut tested);
                    tested.iter().any(|t| of.contains(t))
                };
                let some: Vec<(V, bool)> = above.iter().copied().filter(|&(c, _)| about(c)).take(6).collect();
                if !some.is_empty() {
                    out.insert(i, some);
                }
            }
        }
        out
    }

    fn facts(&self, v: V) -> Facts {
        match v {
            V::Inst(i) => self.at[i as usize],
            V::Const(_) => self.m.float_k(v).map_or(Facts::PLAIN, Facts::of),
            _ => Facts::PLAIN,
        }
    }

    /// `a / x`.
    fn reciprocal(a: Facts, x: Facts) -> Facts {
        let mut wild = (a.wild | x.wild) & NAN;
        if a.wild & (PINF | NINF) != 0 {
            wild |= PINF | NINF | if x.wild & (PINF | NINF) != 0 { NAN } else { 0 };
        }
        let over = x.over_zero();
        if over != 0 {
            wild |= if a.ge0 { over } else { PINF | NINF } | if a.zero() { NAN } else { 0 };
        }
        let top = a.top() + if x.zero() { 0 } else { size(-x.low) };
        if top > MOST {
            wild |= PINF | NINF;
        }
        // (A zero with no sign is as one above it.)
        let (above, below) = (x.ge0 && over & NINF == 0, x.le0 && !x.zero());
        let ge0 = a.ge0 && above || a.le0 && below;
        let le0 = a.ge0 && below || a.le0 && above;
        let low = if a.zero() || x.wild & (PINF | NINF) != 0 {
            NONE
        } else {
            a.low - x.top().max(ORDINARY)
        };
        let f = Facts {
            wild,
            ge0,
            le0,
            minus: !ge0 || a.minus,
            low: if low < LEAST { NONE } else { low },
            up: if le0 { 0 } else { top.min(127) },
            down: if ge0 { 0 } else { top.min(127) },
            lo: if ge0 { 0.0 } else { NO_LO },
            hi: if le0 { 0.0 } else { NO_HI },
        };
        if a.ge0 && x.lo > 0.0 && a.lo <= a.hi && x.lo <= x.hi {
            // (With room for the last bits: the host divides in its own way.)
            let lo = if x.wild & PINF != 0 { 0.0 } else { a.lo / x.hi * 0.999_999 };
            return f.within(lo, a.hi / x.lo * 1.000_001);
        }
        f
    }

    fn unary(code: i64, x: Facts) -> Facts {
        let infinite = x.wild & (PINF | NINF) != 0;
        match code {
            ABS => x.abs(),
            // Saturated: a NaN gives zero.
            7 => Facts {
                wild: 0,
                ge0: true,
                le0: false,
                minus: x.minus,
                low: if x.ge0 && x.wild & NAN == 0 { x.low.min(0) } else { NONE },
                up: 0,
                down: 0,
                lo: if x.wild & (NAN | NINF) == 0 { x.lo.clamp(0.0, 1.0) } else { 0.0 },
                hi: if x.wild & PINF == 0 { x.hi.clamp(0.0, 1.0) } else { 1.0 },
            },
            // Cosine, sine and the rest of the circle.
            12 | 13 => Facts { wild: if x.wild != 0 { NAN } else { 0 }, lo: -1.0, hi: 1.0, ..Facts::PLAIN },
            14..=20 => Facts { wild: if x.wild != 0 { NAN } else { 0 }, ..Facts::PLAIN },
            // 2^x: past 128 it is an infinity.
            EXP => {
                let (fits, deep) = (x.hi <= 127.0, x.wild & NINF != 0 || !(x.lo >= -125.0));
                // (With room for the result's last bits.)
                Facts {
                    wild: (x.wild & (NAN | PINF)) | if fits { 0 } else { PINF },
                    ge0: true,
                    le0: false,
                    minus: false,
                    low: if deep { NONE } else { x.lo.min(127.0).floor() as i16 - 1 },
                    up: if fits { size(x.hi.ceil() as i16 + 1) } else { 0 },
                    down: 0,
                    lo: if deep { 0.0 } else { x.lo.min(127.0).exp2() * 0.999 },
                    hi: if fits && x.hi.is_finite() { x.hi.exp2() * 1.001 } else { NO_HI },
                }
            }
            // The fraction.
            22 => Facts { wild: if infinite { NAN } else { x.wild & NAN }, ge0: true, lo: 0.0, hi: 1.0, ..Facts::PLAIN },
            LOG => {
                // (That of a number of ordinary size, and past it, is below TALL.)
                let hi = if x.hi <= 1.0 {
                    0.0
                } else if x.wild & PINF != 0 {
                    NO_HI
                } else if x.hi.is_finite() {
                    x.hi.log2() + 0.01
                } else {
                    f32::from(x.up.max(TALL))
                };
                let lo = if x.lo >= 1.0 {
                    0.0
                } else if x.lo > 0.0 {
                    x.lo.log2() - 0.01
                } else if x.low != NONE {
                    f32::from(x.low) - 0.01
                } else {
                    NO_LO
                };
                Facts {
                    wild: (x.wild & (NAN | PINF)) | if x.zero() { NINF } else { 0 } | if x.ge0 { 0 } else { NAN },
                    ..Facts::PLAIN
                }
                .within(lo, hi)
            }
            SQRT => Facts {
                wild: (x.wild & (NAN | PINF)) | if x.ge0 { 0 } else { NAN },
                ge0: true,
                le0: false,
                minus: x.minus,
                low: if x.zero() { NONE } else { (x.low - 1).div_euclid(2).max(LEAST) },
                up: size((x.up + 1) / 2),
                down: 0,
                lo: if x.lo > 0.0 { x.lo.sqrt() * 0.999_999 } else { 0.0 },
                hi: if x.hi <= 1.0 { 1.0 } else { x.hi.sqrt() * 1.000_001 },
            },
            RSQRT => Facts {
                wild: (x.wild & NAN) | x.over_zero() | if x.ge0 { 0 } else { NAN },
                ge0: x.ge0 && x.over_zero() & NINF == 0,
                le0: false,
                minus: false,
                low: if x.wild & PINF != 0 { NONE } else { -(x.up.max(ORDINARY) + 1) / 2 },
                up: if x.zero() { 0 } else { size((1 - x.low) / 2) },
                down: 0,
                lo: if x.ge0 && x.over_zero() & NINF == 0 { 0.0 } else { NO_LO },
                hi: if x.lo > 0.0 { 1.000_001 / x.lo.sqrt() } else { NO_HI },
            },
            // Rounded.
            26..=29 => Facts { minus: x.minus || !x.ge0, low: NONE, lo: x.lo.floor(), hi: x.hi.ceil(), ..x },
            // Derivatives.
            83..=86 => Facts {
                wild: if x.wild != 0 { NAN | PINF | NINF } else { 0 },
                up: x.top(),
                down: x.top(),
                ..Facts::PLAIN
            },
            _ => Facts { wild: x.wild, up: x.top(), down: x.top(), ..Facts::PLAIN },
        }
    }

    /// The greater of two, or the lesser: with a NaN, the other one.
    fn extreme(greater: bool, a: Facts, b: Facts) -> Facts {
        if !greater {
            return Self::extreme(true, a.neg(), b.neg()).neg();
        }
        let may = |x: Facts, bits: u8| x.wild & bits != 0;
        let mut wild = (a.wild | b.wild) & PINF;
        if may(a, NINF) && may(b, NINF | NAN) || may(b, NINF) && may(a, NINF | NAN) {
            wild |= NINF;
        }
        wild |= a.wild & b.wild & NAN;
        let (sure_a, sure_b) = (!may(a, NAN), !may(b, NAN));
        // (Of two the greater is not the one far below.)
        let (near_a, near_b) = (sure_a && !may(a, NINF), sure_b && !may(b, NINF));
        // It is one of the two, and at least each that is a number and not below zero.
        let mut low = a.low.min(b.low);
        for (x, sure) in [(a, sure_a), (b, sure_b)] {
            if x.ge0 && sure {
                low = low.max(x.low);
            }
        }
        // Below zero the one nearer to it (with a NaN, the other).
        let down = match (near_a, near_b) {
            (true, true) => a.down.min(b.down),
            (false, true) => b.down,
            (true, false) => a.down,
            (false, false) => a.down.max(b.down),
        };
        Facts {
            wild,
            ge0: a.ge0 && b.ge0 || a.ge0 && sure_a || b.ge0 && sure_b,
            le0: a.le0 && b.le0,
            minus: a.minus || b.minus,
            low,
            up: a.up.max(b.up),
            down,
            lo: match (near_a, near_b) {
                (true, true) => a.lo.max(b.lo),
                (false, true) => b.lo,
                (true, false) => a.lo,
                (false, false) => a.lo.min(b.lo),
            },
            hi: a.hi.max(b.hi),
        }
    }

    /// What `v` is where `cond` came out as `truth`, for the arm of a select: a
    /// reciprocal, a root or a logarithm behind the test of what it is made from.
    fn behind(&self, v: V, cond: V, truth: bool) -> Facts {
        let plain = self.facts(v);
        if plain.wild == 0 && plain.top() == 0 {
            return plain;
        }
        self.after(v, cond, truth)
    }

    /// What `x` is where operation `i` runs, by the branches that lead there.
    fn here(&self, i: u32, x: V) -> Facts {
        let known = self.taken.get(&i).map_or(&[][..], |t| t);
        known.iter().fold(self.facts(x), |f, &(cond, truth)| f.meet(self.after(x, cond, truth)))
    }

    /// [`Self::behind`], of a value that is no infinity or NaN too.
    fn after(&self, v: V, cond: V, truth: bool) -> Facts {
        let plain = self.facts(v);
        let m = self.m;
        let both = if truth { Bin::And } else { Bin::Or };
        match m.op_of(cond) {
            Some(&Op::Bin(op, a, b)) if op == both => {
                self.after(v, a, truth).meet(self.after(v, b, truth))
            }
            Some(Op::Call(f, args)) if m.funcs[*f as usize].name.starts_with("dx.op.isSpecialFloat") => {
                let &[code, x] = args.as_slice() else { return plain };
                let gone = match (m.int_value(code), truth) {
                    (Some(IS_NAN), false) => NAN,
                    (Some(IS_INF), false) => PINF | NINF,
                    (Some(IS_FINITE), true) => PINF | NINF | NAN,
                    _ => return plain,
                };
                let f = self.facts(x);
                let known = Facts { wild: f.wild & !gone, ..f };
                if m.float_of(v) == x { known } else { self.with(v, x, known).unwrap_or(plain) }
            }
            Some(&Op::Cmp(p, x, y)) => {
                let Some((mut x, mut known)) = self.compared(p, x, y, truth) else { return plain };
                loop {
                    if let Some(f) = self.with(v, x, known) {
                        return f;
                    }
                    // What that says of the value `x` is the magnitude of, or the negative.
                    if let Some(inner) = m.unary_arg(x, UNARY, ABS) {
                        let f = self.facts(inner);
                        let gone = if known.wild & PINF == 0 { PINF | NINF } else { 0 } | (!known.wild & NAN);
                        known = Facts {
                            wild: f.wild & !gone,
                            low: f.low.max(known.low),
                            up: f.up.min(known.up),
                            down: f.down.min(known.up),
                            ..f
                        }
                        .within(f.lo.max(-known.hi), f.hi.min(known.hi));
                        x = inner;
                    } else if let Some(inner) = m.negated_float(x) {
                        known = Facts { minus: true, ..known.neg() };
                        x = inner;
                    } else {
                        return plain;
                    }
                }
            }
            _ => plain,
        }
    }

    /// What a compare that came out as `truth` says of the value it compares with a
    /// constant.
    fn compared(&self, p: u8, x: V, y: V, truth: bool) -> Option<(V, Facts)> {
        self.compared_as(p, x, y, truth, |v| self.facts(v))
    }

    fn compared_as(&self, p: u8, x: V, y: V, truth: bool, of: impl Fn(V) -> Facts) -> Option<(V, Facts)> {
        let m = self.m;
        let (x, k, p) = if let Some(k) = m.f32_value(y) {
            (x, k, p)
        } else {
            let turned = match p {
                pred::OGT => pred::OLT,
                pred::OGE => pred::OLE,
                pred::OLT => pred::OGT,
                pred::OLE => pred::OGE,
                pred::UGT => pred::ULT,
                pred::UGE => pred::ULE,
                pred::ULT => pred::UGT,
                pred::ULE => pred::UGE,
                p => p,
            };
            (y, m.f32_value(x)?, turned)
        };
        // As the compare that is true (one that fails fails for a NaN too, or for none).
        let p = if truth {
            p
        } else {
            match p {
                pred::OEQ => pred::UNE,
                pred::UNE => pred::OEQ,
                pred::OGT => pred::ULE,
                pred::OGE => pred::ULT,
                pred::OLT => pred::UGE,
                pred::OLE => pred::UGT,
                pred::UGT => pred::OLE,
                pred::UGE => pred::OLT,
                pred::ULT => pred::OGE,
                pred::ULE => pred::OGT,
                _ => return None,
            }
        };
        let f = of(x);
        let mut wild = f.wild;
        if matches!(p, pred::OGT | pred::OGE | pred::OLT | pred::OLE) {
            wild &= !NAN;
        }
        if matches!(p, pred::OGT | pred::UGT) || matches!(p, pred::OGE | pred::UGE) && k > f32::NEG_INFINITY {
            wild &= !NINF;
        }
        if matches!(p, pred::OLT | pred::ULT) || matches!(p, pred::OLE | pred::ULE) && k < f32::INFINITY {
            wild &= !PINF;
        }
        let least = f32::MIN_POSITIVE;
        let above = matches!(p, pred::OGT | pred::UGT) && k >= 0.0 || matches!(p, pred::OGE | pred::UGE) && k >= least;
        let below = matches!(p, pred::OLT | pred::ULT) && k <= 0.0 || matches!(p, pred::OLE | pred::ULE) && k <= -least;
        let limit = Facts::of(k);
        // (A limit a NaN passes too is one of the numbers alone.)
        let (lo, hi) = match p {
            pred::OGT | pred::OGE | pred::UGT | pred::UGE => (f.lo.max(k), f.hi),
            pred::OLT | pred::OLE | pred::ULT | pred::ULE => (f.lo, f.hi.min(k)),
            pred::OEQ | pred::UEQ if k.is_finite() => (f.lo.max(k), f.hi.min(k)),
            _ => (f.lo, f.hi),
        };
        let known = match p {
            pred::UNE if k == 0.0 => f.nonzero(),
            _ if above => {
                Facts { wild, ge0: true, le0: false, low: f.nonzero().low.max(limit.low), down: 0, ..f.nonzero() }
            }
            _ if below => {
                Facts { wild, ge0: false, le0: true, low: f.nonzero().low.max(limit.low), up: 0, ..f.nonzero() }
            }
            pred::OGE | pred::UGE if k >= 0.0 => Facts { wild, ge0: true, down: 0, ..f },
            // Between zero and a number.
            pred::OLT | pred::OLE if k.is_finite() && k > 0.0 => Facts { wild, up: f.up.min(limit.up), ..f },
            pred::OLT | pred::OLE | pred::OGT | pred::OGE | pred::ULT | pred::ULE | pred::UGT | pred::UGE => Facts { wild, ..f },
            _ => return None,
        };
        Some((x, known.within(lo, hi)))
    }

    /// `v` computed again with `known` for `x`. `None`: not made of it, as far as is looked.
    fn with(&self, v: V, x: V, known: Facts) -> Option<Facts> {
        self.again(v, x, known, 10, &mut HashMap::new())
    }

    fn again(&self, v: V, x: V, known: Facts, depth: u32, seen: &mut HashMap<u32, Option<Facts>>) -> Option<Facts> {
        if v == x {
            return Some(known);
        }
        let m = self.m;
        let V::Inst(i) = v else { return None };
        if let Some(&f) = seen.get(&i) {
            return f;
        }
        let depth = depth.checked_sub(1)?;
        if seen.len() >= 40 {
            return None;
        }
        seen.insert(i, None);
        let mut get = |y: V| self.again(y, x, known, depth, seen);
        let or = |y: V, f: Option<Facts>| f.unwrap_or_else(|| self.facts(y));
        let f = match &m.insts[i as usize].op {
            Op::Bin(Bin::SDiv, a, b) if m.holds_f32(v) => {
                let (fa, fb) = (get(*a), get(*b));
                (fa.is_some() || fb.is_some()).then(|| self.divided(i, or(*a, fa), or(*b, fb).meet(self.here(i, *b))))
            }
            Op::Bin(Bin::Mul | Bin::ExactMul, a, b) if m.holds_f32(v) => {
                let (fa, fb) = (get(*a), get(*b));
                (fa.is_some() || fb.is_some()).then(|| {
                    if a == b { Facts::square(or(*a, fa)) } else { Facts::mul(or(*a, fa), or(*b, fb), false) }
                })
            }
            Op::Bin(Bin::Sub, z, b) if m.holds_f32(v) && m.f32_value(*z) == Some(0.0) => get(*b).map(Facts::neg),
            Op::Bin(op @ (Bin::Add | Bin::ExactAdd | Bin::Sub), a, b) if m.holds_f32(v) => {
                let (fa, fb) = (get(*a), get(*b));
                (fa.is_some() || fb.is_some()).then(|| {
                    let (fa, fb) = (or(*a, fa), or(*b, fb));
                    self.summed(i, Facts::add(fa, if *op == Bin::Sub { fb.neg() } else { fb }))
                })
            }
            Op::Call(f, args) if m.funcs[*f as usize].name == "dx.op.tertiary.f32" && matches!(m.int_value(args[0]), Some(46 | 47)) => {
                let (fa, fb, fc) = (get(args[1]), get(args[2]), get(args[3]));
                (fa.is_some() || fb.is_some() || fc.is_some()).then(|| {
                    self.summed(i, Facts::mad(or(args[1], fa), or(args[2], fb), or(args[3], fc), args[1] == args[2]))
                })
            }
            Op::Call(f, args) if m.funcs[*f as usize].name == "dx.op.binary.f32" && matches!(m.int_value(args[0]), Some(35 | 36)) => {
                let (fa, fb) = (get(args[1]), get(args[2]));
                (fa.is_some() || fb.is_some())
                    .then(|| Self::extreme(m.int_value(args[0]) == Some(35), or(args[1], fa), or(args[2], fb)))
            }
            &Op::Select(c, zero, p)
                if m.f32_value(zero).map(f32::to_bits) == Some(0) && self.legacy(c, p).is_some() =>
            {
                let (a, b) = self.legacy(c, p)?;
                let (fa, fb) = (get(a), get(b));
                (fa.is_some() || fb.is_some())
                    .then(|| Facts::mul(or(a, fa), or(b, fb), true).join(Facts::of(0.0)))
            }
            &Op::Select(_, a, b) => {
                let (fa, fb) = (get(a), get(b));
                (fa.is_some() || fb.is_some()).then(|| or(a, fa).join(or(b, fb)))
            }
            &Op::Cast(Cast::Bitcast, y) => get(y),
            Op::Call(f, args) if m.funcs[*f as usize].name == UNARY => {
                let code = m.int_value(*args.first()?)?;
                let y = *args.get(1)?;
                get(y).map(|f| self.rooted(i, code, f.meet(self.here(i, y))))
            }
            _ => None,
        };
        seen.insert(i, f);
        f
    }

    /// `a / x` as operation `i` computes it.
    fn divided(&self, i: u32, a: Facts, x: Facts) -> Facts {
        let f = Self::reciprocal(a, x);
        // (What it multiplies is as small as it is large.)
        if self.unit.contains(&i) { Facts { wild: a.wild | x.wild & NAN, up: 0, down: 0, ..f } } else { f }
    }

    /// Operation `i`, a function of `x` alone.
    fn rooted(&self, i: u32, code: i64, x: Facts) -> Facts {
        let f = Self::unary(code, x);
        if self.unit.contains(&i) { Facts { up: 0, ..f } } else { f }
    }

    /// `f`, of the sum operation `i` makes, with what its terms say of each other.
    fn summed(&self, i: u32, f: Facts) -> Facts {
        if !f.zero() {
            return f;
        }
        match self.away[i as usize] {
            NONE => f,
            low => Facts { low, minus: false, ..f },
        }
    }

    /// Where a sum is never zero by what its terms are: the least power of two it can be.
    /// `k * n + c` of an integer `n` steps over zero, as `n / 127.5 - 1` does, and a
    /// number with one of its own sign added (`x + (x < 0 ? -1 : 1)`) stays past that one.
    fn away_from_zero(&self, i: u32) -> Option<i16> {
        let m = self.m;
        let (product, term, c) = match &m.insts[i as usize].op {
            &Op::Bin(Bin::Add | Bin::ExactAdd, a, b) if m.holds_f32(V::Inst(i)) => {
                let (x, c) = if m.f32_value(a).is_some() || matches!(m.op_of(a), Some(Op::Select(_, x, y)) if m.f32_value(*x).is_some() && m.f32_value(*y).is_some()) {
                    (b, a)
                } else {
                    (a, b)
                };
                (self.product_of(x), Some(x), c)
            }
            Op::Call(f, args) if m.funcs[*f as usize].name == "dx.op.tertiary.f32" && matches!(m.int_value(args[0]), Some(46 | 47)) => {
                (Some((args[1], args[2])), None, args[3])
            }
            _ => return None,
        };
        if let Some(c) = m.f32_value(c).filter(|c| c.is_normal()) {
            let (a, b) = product?;
            let (k, n) = if let Some(k) = m.f32_value(a) { (k, b) } else { (m.f32_value(b)?, a) };
            let &Op::Cast(cast @ (Cast::UiToFp | Cast::SiToFp), n) = m.op_of(n)? else { return None };
            if !k.is_normal() {
                return None;
            }
            let (lo, hi) = if cast == Cast::SiToFp { m.int_range(n, 6) } else { (0, i64::from(m.most_of_int(n, 6))) };
            let (k, c) = (f64::from(k), f64::from(c));
            let at = |n: f64| {
                let p = k * n.clamp(lo as f64, hi as f64);
                // (Each step rounds; the greater numbers it is made of leave that much.)
                (p + c).abs() - (p.abs() + c.abs()) * 2f64.powi(-22)
            };
            let turn = -c / k;
            let least = at(turn.floor()).min(at(turn.ceil()));
            return (least > 0.0).then(|| (least.log2().floor() as i16).max(LEAST));
        }
        let &Op::Select(cond, t, f) = m.op_of(c)? else { return None };
        let &Op::Cmp(p, x, y) = m.op_of(cond)? else { return None };
        let same = |v: V| {
            Some(v) == term
                || product.is_some_and(|(a, b)| self.product_of(v).is_some_and(|q| q == (a, b) || q == (b, a)))
        };
        let mut least = i16::MAX;
        for (k, truth) in [(t, true), (f, false)] {
            let k = m.f32_value(k).filter(|k| k.is_normal())?;
            let (v, sign) = self.compared_as(p, x, y, truth, |_| Facts::PLAIN)?;
            if !same(v) || !(if k > 0.0 { sign.ge0 } else { sign.le0 }) {
                return None;
            }
            least = least.min(Facts::of(k).low - 1);
        }
        Some(least)
    }

    /// The factors of a product, guarded or not.
    fn product_of(&self, v: V) -> Option<(V, V)> {
        match *self.m.op_of(v)? {
            Op::Bin(Bin::Mul | Bin::ExactMul, a, b) if self.m.holds_f32(v) => Some((a, b)),
            Op::Select(c, zero, p) if self.m.f32_value(zero).map(f32::to_bits) == Some(0) => self.legacy(c, p),
            _ => None,
        }
    }

    /// `x & 0x80000000`.
    fn sign_bit(&self, v: V) -> bool {
        self.m.and_mask(v, 0x8000_0000).is_some()
    }

    /// The factors of a legacy product whose select asks `cond`.
    fn legacy(&self, cond: V, p: V) -> Option<(V, V)> {
        let m = self.m;
        let &Op::Bin(Bin::Mul, a, b) = m.op_of(p)? else { return None };
        let mut atoms = Vec::new();
        m.guard_atoms(cond, &mut atoms);
        let (ma, mb) = (m.magnitude_of(a), m.magnitude_of(b));
        let asked = |x: V| atoms.iter().any(|&v| m.tested_for_zero(v).is_some_and(|y| m.magnitude_of(y) == x));
        (asked(ma) && asked(mb)).then_some((a, b))
    }

    fn eval(&self, i: u32) -> Facts {
        let m = self.m;
        let inst = &m.insts[i as usize];
        let float = matches!(m.types[inst.ty.0 as usize], TypeDef::Float);
        match &inst.op {
            Op::Phi(arms) => arms.iter().map(|&(v, _)| self.facts(v)).reduce(Facts::join).unwrap_or(Facts::PLAIN),
            Op::Select(c, t, f) => {
                if float
                    && m.f32_value(*t).map(f32::to_bits) == Some(0)
                    && let Some((a, b)) = self.legacy(*c, *f)
                {
                    let p = if a == b { Facts::square(self.facts(a)) } else { Facts::mul(self.facts(a), self.facts(b), true) };
                    return p.join(Facts::of(0.0));
                }
                self.behind(*t, *c, true).join(self.behind(*f, *c, false))
            }
            Op::Bin(op, a, b) if float => {
                let (fa, fb) = (self.facts(*a), self.facts(*b));
                match op {
                    Bin::Add | Bin::ExactAdd => self.summed(i, Facts::add(fa, fb)),
                    Bin::Sub if m.f32_value(*a) == Some(0.0) => fb.neg(),
                    Bin::Sub => Facts::add(fa, fb.neg()),
                    Bin::Mul | Bin::ExactMul if a == b => Facts::square(fa),
                    Bin::Mul | Bin::ExactMul => Facts::mul(fa, fb, false),
                    _ => self.divided(i, fa, self.here(i, *b)),
                }
            }
            // The bits of a value as an integer, and back.
            Op::Bin(op, a, b) => {
                // (A constant is a number here: -1 has the bits of a NaN.)
                let bits = |v: V| if m.int_k(v).is_some() { Facts::PLAIN } else { self.facts(v) };
                let (a, b) = if m.int_k(*a).is_some() { (*b, *a) } else { (*a, *b) };
                let (fa, fb) = (bits(a), bits(b));
                match (op, m.int_k(b).map(|(_, k)| k as u32)) {
                    (Bin::And, Some(0x7fff_ffff)) => fa.abs(),
                    (Bin::Or, Some(0x8000_0000)) => fa.abs().neg(),
                    (Bin::Xor, Some(0x8000_0000)) => fa.neg(),
                    (Bin::Or, Some(k)) if k & 0x7f80_0000 == 0x7f80_0000 => {
                        Facts { wild: PINF | NINF | NAN, ..Facts::PLAIN }
                    }
                    // The sign of one with the magnitude of the other.
                    (Bin::And, Some(0x8000_0000)) => Facts::of(0.0),
                    (Bin::Or, None) if self.sign_bit(a) || self.sign_bit(b) => {
                        let f = if self.sign_bit(a) { fb } else { fa };
                        f.join(f.abs().neg())
                    }
                    (Bin::Xor, None) if self.sign_bit(a) || self.sign_bit(b) => {
                        let f = if self.sign_bit(a) { fb } else { fa };
                        f.join(f.neg())
                    }
                    _ => {
                        let top = fa.top().max(fb.top());
                        Facts { wild: spread(fa.wild | fb.wild), up: top, down: top, ..Facts::PLAIN }
                    }
                }
            }
            Op::Cast(Cast::Bitcast, v) => self.facts(*v),
            Op::Cast(Cast::UiToFp, v) => {
                let small = matches!(m.types[m.type_of(*v).0 as usize], TypeDef::Int(n) if n <= 32);
                Facts { minus: false, ..Facts::PLAIN }.within(0.0, if small { m.most_of_int(*v, 6) as f32 } else { NO_HI })
            }
            Op::Cast(Cast::SiToFp, v) => {
                let (lo, hi) = m.int_range(*v, 6);
                Facts { minus: false, ..Facts::PLAIN }.within(lo as f32, hi as f32)
            }
            Op::Cast(Cast::Trunc | Cast::ZExt | Cast::SExt, v) => {
                Facts { wild: spread(self.facts(*v).wild), ..Facts::PLAIN }
            }
            Op::Load(_) | Op::AtomicRmw(..) | Op::CmpXchg(..) => {
                Facts { wild: self.memory.wild, up: self.memory.up, down: self.memory.down, ..Facts::PLAIN }
            }
            Op::Extract(v, _) => {
                let f = self.facts(*v);
                Facts { wild: f.wild, up: f.up, down: f.down, ..Facts::PLAIN }
            }
            Op::Call(f, args) => self.call(i, &m.funcs[*f as usize].name, args),
            _ => Facts::PLAIN,
        }
    }

    fn call(&self, i: u32, name: &str, args: &[V]) -> Facts {
        let m = self.m;
        let code = args.first().and_then(|&v| m.int_value(v)).unwrap_or(-1);
        let at = |n: usize| args.get(n).map_or(Facts::PLAIN, |&v| self.facts(v));
        let product = |a: usize, b: usize| {
            if args.get(a) == args.get(b) { Facts::square(at(a)) } else { Facts::mul(at(a), at(b), false) }
        };
        // Any of the operands, or something of about their size.
        let any = |spread_it: bool| {
            args.iter().skip(1).map(|&v| self.facts(v)).fold(Facts::PLAIN, |f, x| Facts {
                wild: f.wild | if spread_it { spread(x.wild) } else { x.wild },
                up: f.up.max(x.top()),
                down: f.down.max(x.top()),
                ..f
            })
        };
        match (name, code) {
            (UNARY, code) => self.rooted(i, code, args.get(1).map_or(Facts::PLAIN, |&x| self.here(i, x))),
            ("dx.op.binary.f32", 35 | 36) => Self::extreme(code == 35, at(1), at(2)),
            ("dx.op.tertiary.f32", 46 | 47) => {
                self.summed(i, Facts::mad(at(1), at(2), at(3), args[1] == args[2]))
            }
            ("dx.op.dot2.f32" | "dx.op.dot3.f32" | "dx.op.dot4.f32", _) => {
                let n = (args.len() - 1) / 2;
                // (The host may round once or twice: of the limits the sign alone is kept.)
                let f = (1..=n).map(|k| Facts { lo: NO_LO, hi: NO_HI, ..product(k, k + n) }).reduce(Facts::add);
                f.unwrap_or(Facts::PLAIN)
            }
            ("dx.op.binary.f32" | "dx.op.tertiary.f32", _) => any(false),
            // Another lane's value: what is known holds in every lane.
            _ if passed_on(name) => at(1),
            // A half in the low bits of an integer, and back; sums over the lanes.
            _ if ["dx.op.legacyF32ToF16", "dx.op.legacyF16ToF32", "dx.op.wave", "dx.op.quad"]
                .iter()
                .any(|p| name.starts_with(p)) =>
            {
                any(true)
            }
            _ => Facts::PLAIN,
        }
    }

    /// The terms of the sum `v` to put right for its sign to be right where it is zero, the
    /// fewest there are: a sum is `-0` only where every term is, so one that never is will
    /// do. `None`: it takes them all.
    fn settled(&self, v: V, right: &[bool], depth: u32) -> Option<Vec<u32>> {
        let m = self.m;
        if !self.facts(v).minus {
            return Some(Vec::new());
        }
        let V::Inst(i) = v else { return None };
        let depth = depth.checked_sub(1)?;
        let of = |v: V| self.settled(v, right, depth);
        match &m.insts[i as usize].op {
            &Op::Select(c, zero, p)
                if m.f32_value(zero).map(f32::to_bits) == Some(0) && self.legacy(c, p).is_some() =>
            {
                Some(if right[i as usize] { Vec::new() } else { vec![i] })
            }
            &Op::Bin(Bin::Add | Bin::ExactAdd, a, b) if m.holds_f32(v) => match (of(a), of(b)) {
                (Some(a), Some(b)) => Some(if a.len() <= b.len() { a } else { b }),
                (a, b) => a.or(b),
            },
            // (`x - y` is `-0` only of `-0` and `+0`.)
            &Op::Bin(Bin::Sub, a, _) if m.holds_f32(v) => of(a),
            Op::Call(f, args) if m.funcs[*f as usize].name == "dx.op.tertiary.f32" => {
                if matches!(m.int_value(args[0]), Some(46 | 47)) { of(args[3]) } else { None }
            }
            _ => None,
        }
    }

    /// The values whose sign counts even where they are zero: what the program writes, the
    /// bits of a float in integer code, and what a reciprocal divides by.
    fn signs_of_zero(&self) -> Vec<bool> {
        let m = self.m;
        let mut out = vec![false; m.insts.len()];
        let mut work: Vec<u32> = Vec::new();
        let mark = |v: V, out: &mut [bool], work: &mut Vec<u32>| {
            if let V::Inst(i) = v
                && !out[i as usize]
            {
                out[i as usize] = true;
                work.push(i);
            }
        };
        for blk in &m.blocks {
            for &i in &blk.body {
                let float = m.holds_f32(V::Inst(i));
                let mut seeds: Vec<V> = Vec::new();
                match &m.insts[i as usize].op {
                    Op::Bin(Bin::SDiv, _, x) if float && self.facts(*x).zero() => seeds.push(*x),
                    Op::Bin(Bin::And, a, b) => {
                        let clear = |k: V| m.int_k(k).is_some_and(|(_, k)| k & 0x8000_0000 == 0);
                        if !clear(*a) && !clear(*b) {
                            seeds.extend([*a, *b]);
                        }
                    }
                    // (With a sign alone a zero stays one.)
                    Op::Bin(Bin::Xor | Bin::Or, a, b) => {
                        let sign = |v: V| self.sign_bit(v) || m.int_k(v).is_some_and(|(_, k)| k & 0x7fff_ffff == 0);
                        if !sign(*b) {
                            seeds.push(*a);
                        }
                        if !sign(*a) {
                            seeds.push(*b);
                        }
                    }
                    Op::Bin(_, a, b) if !float => seeds.extend([*a, *b]),
                    &Op::Cmp(p, a, b) if p >= pred::EQ => seeds.extend([a, b]),
                    Op::Cast(Cast::Trunc | Cast::ZExt | Cast::SExt, x) => seeds.push(*x),
                    Op::Call(f, args) => match m.funcs[*f as usize].name.as_str() {
                        UNARY => {
                            if m.int_value(args[0]) == Some(RSQRT)
                                && !self.unit.contains(&i)
                                && self.facts(args[1]).zero()
                            {
                                seeds.push(args[1]);
                            }
                        }
                        name if Self::sign_goes_through(name) || sign_is_lost(name) => {}
                        _ => seeds.extend(args.iter().skip(1)),
                    },
                    _ => {}
                }
                for v in seeds {
                    mark(v, &mut out, &mut work);
                }
            }
        }
        let mut stored = false;
        while let Some(i) = work.pop() {
            let op = &m.insts[i as usize].op;
            let sum = match op {
                Op::Bin(Bin::Add | Bin::ExactAdd | Bin::Sub, ..) => m.holds_f32(V::Inst(i)),
                Op::Call(f, _) => m.funcs[*f as usize].name == "dx.op.tertiary.f32",
                _ => false,
            };
            if sum && let Some(few) = self.settled(V::Inst(i), &out, 32) {
                for p in few {
                    mark(V::Inst(p), &mut out, &mut work);
                }
                continue;
            }
            match op {
                // A legacy product is put right where it stands.
                &Op::Select(c, zero, p) if m.f32_value(zero).map(f32::to_bits) == Some(0) && self.legacy(c, p).is_some() => {}
                Op::Select(_, a, b) => {
                    mark(*a, &mut out, &mut work);
                    mark(*b, &mut out, &mut work);
                }
                Op::Load(_) | Op::AtomicRmw(..) | Op::CmpXchg(..) if !stored => {
                    stored = true;
                    for v in m.stored_values() {
                        mark(v, &mut out, &mut work);
                    }
                }
                Op::Load(_) | Op::AtomicRmw(..) | Op::CmpXchg(..) | Op::Cmp(..) => {}
                Op::Cast(Cast::FpToUi | Cast::FpToSi, _) => {}
                Op::Call(f, args) => {
                    let name = m.funcs[*f as usize].name.as_str();
                    let passes = match name {
                        UNARY => matches!(m.int_value(args[0]), Some(7 | 13 | 14 | 16 | 17 | 19 | 20 | 24 | 26..=29 | 83..=86)),
                        _ => Self::sign_goes_through(name),
                    };
                    if passes {
                        for &v in &args[1..] {
                            mark(v, &mut out, &mut work);
                        }
                    }
                }
                op => for_each_operand(op, |v| mark(v, &mut out, &mut work)),
            }
        }
        out
    }

    /// Whether the sign of a zero in the call's result comes from those in its operands.
    fn sign_goes_through(name: &str) -> bool {
        matches!(
            name,
            "dx.op.binary.f32" | "dx.op.tertiary.f32" | "dx.op.dot2.f32" | "dx.op.dot3.f32" | "dx.op.dot4.f32"
        ) || ["dx.op.wave", "dx.op.quad", "dx.op.legacyF32ToF16", "dx.op.legacyF16ToF32"].iter().any(|p| name.starts_with(p))
    }

}

#[cfg(test)]
mod tests;
