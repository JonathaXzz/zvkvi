//! Random programs of the operations the guards of a legacy product depend on, run with
//! the pass and without it: what they write must be the same, bit by bit.

use crate::emit::bitcode::{Attr, Bin, Cast, Const, Module, Op, Rmw, Term, TypeDef, V, pred};
use std::collections::HashMap;

/// Every compare of floats.
const P: [u8; 14] = [
    pred::OEQ,
    pred::OGT,
    pred::OGE,
    pred::OLT,
    pred::OLE,
    pred::ONE,
    pred::ORD,
    pred::UNO,
    pred::UEQ,
    pred::UGT,
    pred::UGE,
    pred::ULT,
    pred::ULE,
    pred::UNE,
];

/// Writes a program, one operation on what it has made so far after the other.
struct Maker {
    m: Module,
    /// The block it writes to.
    b: usize,
    seed: u64,
    pool: Vec<V>,
    reads: u32,
    writes: u32,
}

impl Maker {
    fn new(seed: u64) -> Self {
        let mut m = Module::default();
        let b = m.new_block();
        Self {
            m,
            b,
            seed: seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x1234_5678,
            pool: Vec::new(),
            reads: 0,
            writes: 0,
        }
    }

    fn next(&mut self) -> u64 {
        self.seed = self.seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut h = self.seed;
        h = (h ^ h >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        h = (h ^ h >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        h ^ h >> 31
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn some(&mut self) -> V {
        // Newer values more often, so that chains get long.
        let n = self.pool.len();
        let back = if self.below(3) == 0 {
            self.below(n)
        } else {
            self.below(n.min(8))
        };
        self.pool[n - 1 - back]
    }

    fn k(&mut self, x: f32) -> V {
        self.m.f32(x.to_bits())
    }

    /// A number of its own from a resource.
    fn read(&mut self) -> V {
        let (float, int) = (self.m.float(), self.m.int(32));
        let ty = self.m.func_ty(float, vec![int, int, int, int, int]);
        let f = self
            .m
            .function("dx.op.loadInput.f32", ty, Some(Attr::ReadNone), false);
        let args = [4, self.reads, 0, 0, 0].map(|k| self.m.i32(k)).to_vec();
        self.reads += 1;
        self.m.call(self.b, f, args)
    }

    fn write(&mut self, v: V) {
        let (float, int, void) = (self.m.float(), self.m.int(32), self.m.void());
        let ty = self.m.func_ty(void, vec![int, int, int, int, float]);
        let f = self
            .m
            .function("dx.op.storeOutput.f32", ty, Some(Attr::NoUnwind), false);
        let mut args = [5, self.writes, 0, 0].map(|k| self.m.i32(k)).to_vec();
        args.push(v);
        self.writes += 1;
        self.m.call(self.b, f, args);
    }

    fn call(&mut self, name: &str, code: u32, args: &[V]) -> V {
        let (float, int) = (self.m.float(), self.m.int(32));
        let mut params = vec![int];
        params.resize(1 + args.len(), float);
        let ty = self.m.func_ty(float, params);
        let f = self.m.function(name, ty, Some(Attr::ReadNone), false);
        let code = self.m.i32(code);
        self.m.call(self.b, f, [&[code], args].concat())
    }

    fn unary(&mut self, code: u32, x: V) -> V {
        self.call("dx.op.unary.f32", code, &[x])
    }

    fn is(&mut self, code: u32, x: V) -> V {
        let (float, int, bit) = (self.m.float(), self.m.int(32), self.m.int(1));
        let ty = self.m.func_ty(bit, vec![int, float]);
        let f = self
            .m
            .function("dx.op.isSpecialFloat.f32", ty, Some(Attr::ReadNone), false);
        let code = self.m.i32(code);
        self.m.call(self.b, f, vec![code, x])
    }

    fn bin(&mut self, op: Bin, a: V, b: V) -> V {
        self.m.bin(self.b, op, a, b)
    }

    fn neg(&mut self, x: V) -> V {
        let zero = self.k(-0.0);
        self.bin(Bin::Sub, zero, x)
    }

    fn rcp(&mut self, x: V) -> V {
        let one = self.k(1.0);
        self.bin(Bin::SDiv, one, x)
    }

    /// The console's product, as the lowering writes it.
    fn legacy(&mut self, a: V, b: V) -> V {
        let zero = self.k(0.0);
        let p = self.bin(Bin::Mul, a, b);
        if a == b {
            return p;
        }
        let x = self.m.cmp(self.b, pred::OEQ, a, zero);
        let y = self.m.cmp(self.b, pred::OEQ, b, zero);
        let c = self.bin(Bin::Or, x, y);
        self.m.select(self.b, c, zero, p)
    }

    fn choose(&mut self, c: V, a: V, b: V) -> V {
        self.m.select(self.b, c, a, b)
    }

    fn condition(&mut self) -> V {
        let p = P[self.below(P.len())];
        let x = self.some();
        let y = if self.below(4) == 0 {
            self.some()
        } else {
            self.constant()
        };
        let c = if self.below(5) == 0 {
            self.m.cmp(self.b, p, y, x)
        } else {
            self.m.cmp(self.b, p, x, y)
        };
        if self.below(4) == 0 {
            let d = self.condition();
            let op = if self.below(2) == 0 {
                Bin::And
            } else {
                Bin::Or
            };
            return self.bin(op, c, d);
        }
        c
    }

    fn constant(&mut self) -> V {
        const K: [f32; 20] = [
            0.0, 0.0, 0.0, 1.0, 1.0, -1.0, 0.5, 2.0, -2.0, 1e-5, 1e-6, 100.0, 1e4, -0.0, 0.25,
            127.0, 3e38, 1e-37, 5.0, -5.0,
        ];
        let k = K[self.below(K.len())];
        self.k(k)
    }

    fn bits(&mut self, x: V) -> V {
        let int = self.m.int(32);
        self.m.cast(self.b, Cast::Bitcast, x, int)
    }

    fn float(&mut self, x: V) -> V {
        let float = self.m.float();
        self.m.cast(self.b, Cast::Bitcast, x, float)
    }

    fn step(&mut self) {
        let (a, b) = (self.some(), self.some());
        let v = match self.below(58) {
            0..=7 => self.legacy(a, b),
            8 | 9 => self.bin(Bin::Add, a, b),
            10 => self.bin(Bin::Sub, a, b),
            11 => self.bin(Bin::Mul, a, b),
            12 => {
                let k = self.constant();
                self.bin(Bin::Mul, a, k)
            }
            13..=15 => self.rcp(a),
            16 => self.unary(25, a),
            17 => self.unary(24, a),
            18 => self.unary(23, a),
            19 => self.unary(21, a),
            20 => self.unary(6, a),
            21 => self.neg(a),
            22 => self.unary(7, a),
            23 | 24 => {
                let k = if self.below(3) == 0 {
                    b
                } else {
                    self.constant()
                };
                let code = 35 + self.below(2) as u32;
                self.call("dx.op.binary.f32", code, &[a, k])
            }
            25 => {
                let c = self.some();
                self.call("dx.op.tertiary.f32", 46, &[a, b, c])
            }
            26 => {
                let code = 26 + self.below(4) as u32;
                self.unary(code, a)
            }
            27 => self.unary(22, a),
            28 => {
                let c = self.is(9, a);
                let m = self.unary(6, a);
                self.choose(c, m, a)
            }
            29 => {
                let code = 8 + self.below(3) as u32;
                let c = self.is(code, a);
                let zero = self.k(0.0);
                if code == 10 {
                    self.choose(c, a, zero)
                } else {
                    self.choose(c, zero, a)
                }
            }
            30 => {
                // The sign of one with the other.
                let (x, y) = (self.bits(a), self.bits(b));
                let mask = self.m.i32(0x8000_0000);
                let s = self.bin(Bin::And, y, mask);
                let op = if self.below(2) == 0 {
                    Bin::Xor
                } else {
                    Bin::Or
                };
                let r = self.bin(op, x, s);
                self.float(r)
            }
            31 => {
                // A unit vector, by legacy products or by plain ones.
                let c = self.some();
                let plain = self.below(3);
                let v = [a, b, c];
                let zero = self.k(0.0);
                let mut sum = zero;
                for x in v {
                    let q = self.legacy(x, x);
                    sum = if sum == zero {
                        q
                    } else {
                        self.bin(Bin::Add, sum, q)
                    };
                }
                let r = self.unary(25, sum);
                for (i, x) in v.into_iter().enumerate() {
                    let n = if plain == 0 || plain == 1 && i == 2 {
                        self.bin(Bin::Mul, x, r)
                    } else {
                        self.legacy(x, r)
                    };
                    self.pool.push(n);
                }
                return;
            }
            32 => {
                // Through memory.
                let float = self.m.float();
                let at = self.m.global("shared", float, 3);
                self.m.store(self.b, at, a);
                self.m.load(self.b, at)
            }
            33 => {
                let int = self.m.int(32);
                let at = self.m.global("words", int, 3);
                let x = self.bits(a);
                let old = self.m.atomic(self.b, Rmw::Xchg, at, x);
                self.float(old)
            }
            34..=41 => {
                // Something made of `a` behind a test of `a`.
                let a = match self.below(6) {
                    0 => self.unary(24, a),
                    1 => self.rcp(a),
                    2 => self.unary(23, a),
                    _ => a,
                };
                let y = self.made_of(a, b);
                let c = self.test_of(a);
                let other = match self.below(4) {
                    0 => b,
                    1 => a,
                    _ => self.constant(),
                };
                if self.below(2) == 0 {
                    self.choose(c, y, other)
                } else {
                    self.choose(c, other, y)
                }
            }
            42 => {
                // Bits chosen among constants.
                const K: [u32; 6] = [
                    0x7f80_0000,
                    0xff80_0000,
                    0x7fc0_0000,
                    0,
                    0x3f80_0000,
                    0x8000_0000,
                ];
                let mut x = self.bits(a);
                for _ in 0..1 + self.below(2) {
                    let c = self.condition();
                    let k = K[self.below(K.len())];
                    let k = self.m.i32(k);
                    x = if self.below(2) == 0 {
                        self.choose(c, k, x)
                    } else {
                        self.choose(c, x, k)
                    };
                }
                self.float(x)
            }
            43 => {
                let x = self.bits(a);
                let (op, k) = [
                    (Bin::And, 0x7fff_ffff),
                    (Bin::Or, 0x8000_0000),
                    (Bin::Xor, 0x8000_0000),
                    (Bin::Or, 0x7f80_0000),
                ][self.below(4)];
                let k = self.m.i32(k);
                let r = self.bin(op, x, k);
                self.float(r)
            }
            44 => {
                let n = 2 + self.below(2);
                let args: Vec<V> = (0..2 * n).map(|_| self.some()).collect();
                self.call(
                    ["dx.op.dot2.f32", "dx.op.dot3.f32"][n - 2],
                    54 + n as u32 - 2,
                    &args,
                )
            }
            45 => {
                let code = 12 + self.below(2) as u32;
                self.unary(code, a)
            }
            46 => {
                // A factor with its sign changed, the plain one asked about.
                let n = if self.below(2) == 0 {
                    self.neg(a)
                } else {
                    self.unary(6, a)
                };
                let zero = self.k(0.0);
                let p = self.bin(Bin::Mul, n, b);
                let x = self.m.cmp(self.b, pred::OEQ, a, zero);
                let y = self.m.cmp(self.b, pred::OEQ, b, zero);
                let c = self.bin(Bin::Or, x, y);
                self.choose(c, zero, p)
            }
            47 => {
                // The length of a vector, and one of its parts over it.
                let zero = self.k(0.0);
                let mut sum = zero;
                for x in [a, b] {
                    sum = self.call("dx.op.tertiary.f32", 46, &[x, x, sum]);
                }
                let r = self.unary(25, sum);
                let n = self.legacy(a, r);
                self.pool.push(n);
                self.legacy(sum, r)
            }
            48 => {
                // Through sixteen bits.
                let (float, int) = (self.m.float(), self.m.int(32));
                let to = self.m.func_ty(int, vec![int, float]);
                let from = self.m.func_ty(float, vec![int, int]);
                let to = self
                    .m
                    .function("dx.op.legacyF32ToF16", to, Some(Attr::ReadNone), false);
                let from =
                    self.m
                        .function("dx.op.legacyF16ToF32", from, Some(Attr::ReadNone), false);
                let (k, l) = (self.m.i32(130), self.m.i32(131));
                let h = self.m.call(self.b, to, vec![k, a]);
                self.m.call(self.b, from, vec![l, h])
            }
            49 => {
                let float = self.m.float();
                let mask = self.m.i32(255);
                let x = self.bits(a);
                let n = self.bin(Bin::And, x, mask);
                self.m.cast(self.b, Cast::UiToFp, n, float)
            }
            50 | 51 => {
                // An integer in steps: `k * n + c`, that lands on zero or steps over it.
                const K: [(f32, f32); 12] = [
                    (0.007_843_138, -1.0),
                    (0.000_488_400_5, -1.0),
                    (0.003_921_569, -1.0),
                    (2.0, -1.0),
                    (2.0, -4.0),
                    (0.5, -1.0),
                    (0.3, -1.0),
                    (0.3, -0.9),
                    (-1.0, 3.0),
                    (-1.0, 3.5),
                    (1.0, 0.5),
                    (0.1, -0.7),
                ];
                let (k, c) = K[self.below(K.len())];
                let n = self.integer(a);
                let float = self.m.float();
                let cast = if self.below(2) == 0 {
                    Cast::UiToFp
                } else {
                    Cast::SiToFp
                };
                let n = self.m.cast(self.b, cast, n, float);
                let (k, c) = (self.k(k), self.k(c));
                let v = if self.below(2) == 0 {
                    self.call("dx.op.tertiary.f32", 46, &[n, k, c])
                } else {
                    let p = if self.below(2) == 0 {
                        self.legacy(k, n)
                    } else {
                        self.bin(Bin::Mul, k, n)
                    };
                    self.bin(Bin::Add, p, c)
                };
                self.pool.push(v);
                self.made_of(v, b)
            }
            52 | 53 => {
                // One with its own sign added, or something that is nearly that.
                const K: [f32; 8] = [0.0, 0.0, 0.0, -0.0, 1.0, -1.0, 5.0, 1e-5];
                const S: [f32; 6] = [1.0, -1.0, 1.0, -1.0, 0.5, -1e-5];
                let product = self.below(2) == 0;
                let x = if product { self.legacy(a, b) } else { a };
                let p = P[self.below(P.len())];
                let (k, t, f) = (K[self.below(8)], S[self.below(6)], S[self.below(6)]);
                let (k, t, f) = (self.k(k), self.k(t), self.k(f));
                let c = if self.below(3) == 0 {
                    self.m.cmp(self.b, p, k, x)
                } else {
                    self.m.cmp(self.b, p, x, k)
                };
                let one = self.choose(c, t, f);
                let v = if product && self.below(2) == 0 {
                    self.call("dx.op.tertiary.f32", 46, &[a, b, one])
                } else if self.below(2) == 0 {
                    self.bin(Bin::Add, x, one)
                } else {
                    self.bin(Bin::Add, one, x)
                };
                self.pool.push(v);
                self.rcp(v)
            }
            54 => {
                // A power.
                let x = match self.below(4) {
                    0 => self.unary(6, a),
                    1 => self.unary(7, a),
                    2 => {
                        let k = self.constant();
                        self.call("dx.op.binary.f32", 35, &[a, k])
                    }
                    _ => a,
                };
                let l = self.unary(23, x);
                let k = [2.2f32, 0.45, 8.0, 1.0, -1.0, 0.0, 4.0][self.below(7)];
                let k = if self.below(3) == 0 { b } else { self.k(k) };
                let p = if self.below(4) == 0 {
                    self.bin(Bin::Mul, l, k)
                } else {
                    self.legacy(l, k)
                };
                self.unary(21, p)
            }
            55 => {
                let n = self.integer(a);
                let float = self.m.float();
                let cast = if self.below(2) == 0 {
                    Cast::UiToFp
                } else {
                    Cast::SiToFp
                };
                let n = self.m.cast(self.b, cast, n, float);
                self.pool.push(n);
                self.made_of(n, b)
            }
            _ => {
                let c = self.condition();
                self.choose(c, a, b)
            }
        };
        self.pool.push(v);
    }

    /// A small integer out of the bits of `x`: with a sign, a step from one, a choice.
    fn integer(&mut self, x: V) -> V {
        let x = self.bits(x);
        let int = |m: &mut Self, k: u32| m.m.i32(k);
        let (shift, mask) =
            [(27, 31), (16, 255), (22, 7), (20, 2047), (0, u32::MAX)][self.below(5)];
        let shift = int(self, shift);
        let mask = int(self, mask);
        let n = self.bin(Bin::LShr, x, shift);
        let mut n = self.bin(Bin::And, n, mask);
        for _ in 0..self.below(3) {
            let k = [1u32, 3, 24, 128, u32::MAX, 5][self.below(6)];
            let k = int(self, k);
            n = match self.below(4) {
                0 => self.bin(Bin::Add, n, k),
                1 => self.bin(Bin::Sub, n, k),
                2 => self.bin(Bin::Sub, k, n),
                _ => {
                    let c = self.condition();
                    self.choose(c, n, k)
                }
            };
        }
        n
    }

    /// A test of `a`, its magnitude or its negative, alone or with another.
    fn test_of(&mut self, a: V) -> V {
        let tested = match self.below(4) {
            0 => self.unary(6, a),
            1 => self.neg(a),
            _ => a,
        };
        let c = if self.below(4) == 0 {
            let code = 8 + self.below(3) as u32;
            self.is(code, tested)
        } else {
            let p = P[self.below(P.len())];
            let k = self.constant();
            if self.below(4) == 0 {
                self.m.cmp(self.b, p, k, tested)
            } else {
                self.m.cmp(self.b, p, tested, k)
            }
        };
        if self.below(4) == 0 {
            let d = self.condition();
            let op = if self.below(2) == 0 {
                Bin::And
            } else {
                Bin::Or
            };
            return self.bin(op, c, d);
        }
        c
    }

    /// Something made of `x`, in one or two steps.
    fn made_of(&mut self, x: V, y: V) -> V {
        let mut v = x;
        for _ in 0..self.below(3) {
            v = match self.below(12) {
                0..=3 => self.rcp(v),
                4 => self.unary(23, v),
                5 => self.unary(25, v),
                6 => self.unary(24, v),
                7 => self.unary(21, v),
                8 => self.neg(v),
                9 => self.legacy(v, y),
                10 => {
                    let k = self.constant();
                    self.bin(Bin::Add, v, k)
                }
                _ => {
                    let k = self.constant();
                    self.bin(Bin::Mul, v, k)
                }
            };
        }
        v
    }

    /// Two ways that join.
    fn fork(&mut self, steps: usize) {
        let (from, left, right, join) = (
            self.b,
            self.m.new_block(),
            self.m.new_block(),
            self.m.new_block(),
        );
        let (x, y) = (self.some(), self.some());
        // (Half of them ask about what they go on to compute with.)
        let about = self.below(2) == 0;
        let c = if about {
            self.test_of(x)
        } else {
            self.condition()
        };
        self.m.terminate(from, Term::CondBr(c, left, right));
        let old = self.pool.len();
        let mut ends = Vec::new();
        for way in [left, right] {
            self.b = way;
            if about {
                for _ in 0..2 {
                    let v = self.made_of(x, y);
                    let v = if self.below(2) == 0 {
                        self.rcp(v)
                    } else {
                        self.unary(25, v)
                    };
                    self.pool.push(v);
                }
            }
            for _ in 0..steps {
                self.step();
            }
            let vs: Vec<V> = (0..2).map(|_| self.some()).collect();
            let bits = if self.below(2) == 0 {
                let k = [0x7f80_0000, 0xff80_0000, 0x7fc0_0000, 0][self.below(4)];
                self.m.i32(k)
            } else {
                let x = self.some();
                self.bits(x)
            };
            self.pool.truncate(old);
            self.m.terminate(self.b, Term::Br(join));
            ends.push((self.b, vs, bits));
        }
        self.b = join;
        let (float, int) = (self.m.float(), self.m.int(32));
        for n in 0..2 {
            let p = self.m.phi(join, float);
            self.m
                .set_phi(p, ends.iter().map(|e| (e.1[n], e.0)).collect());
            self.pool.push(p);
        }
        let p = self.m.phi(join, int);
        self.m.set_phi(p, ends.iter().map(|e| (e.2, e.0)).collect());
        let v = self.float(p);
        self.pool.push(v);
    }

    /// A program of about `steps` operations, a loop around some of them.
    fn program(mut self, steps: usize) -> Module {
        for _ in 0..5 {
            let v = self.read();
            self.pool.push(v);
        }
        let one = self.k(1.0);
        self.pool.push(one);
        let head = self.below(steps);
        for _ in 0..head {
            self.step();
        }
        if self.below(2) == 0 {
            let (entry, looped, exit) = (self.b, self.m.new_block(), self.m.new_block());
            self.m.terminate(entry, Term::Br(looped));
            let (int, float) = (self.m.int(32), self.m.float());
            let count = self.m.phi(looped, int);
            let mut carried = Vec::new();
            for _ in 0..3 {
                let init = self.some();
                let p = self.m.phi(looped, float);
                carried.push((init, p));
            }
            self.pool.extend(carried.iter().map(|c| c.1));
            self.b = looped;
            for _ in 0..steps / 2 {
                self.step();
            }
            let (zero, one, three) = (self.m.i32(0), self.m.i32(1), self.m.i32(3));
            let more = self.bin(Bin::Add, count, one);
            self.m.set_phi(count, vec![(zero, entry), (more, looped)]);
            for (init, p) in carried {
                let v = self.some();
                self.m.set_phi(p, vec![(init, entry), (v, looped)]);
            }
            let go = self.m.cmp(looped, pred::IULT, more, three);
            self.m.terminate(looped, Term::CondBr(go, looped, exit));
            self.b = exit;
        }
        for n in head..steps {
            if n % 12 == 5 {
                self.fork(3);
            }
            self.step();
        }
        for _ in 0..8 {
            let v = self.some();
            self.write(v);
            let s = self.unary(7, v);
            self.write(s);
        }
        self.m.terminate(self.b, Term::Ret);
        self.m
    }
}

fn mix(mut h: u64) -> u64 {
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ h >> 31
}

/// A finite number of ordinary size: zero and one often, few others in every third run.
fn number(h: u64, few: bool) -> f32 {
    const FEW: [f32; 12] = [
        0.0, 0.0, 0.0, 1.0, 1.0, 1.0, -1.0, 0.5, -0.5, 2.0, 0.25, 4.0,
    ];
    if few {
        return FEW[(mix(h ^ 0x52) % 12) as usize];
    }
    let u = (mix(h ^ 0x55) >> 40) as f32 / (1u64 << 24) as f32;
    let x = match mix(h) % 20 {
        0..=2 => 0.0,
        3 | 4 => 1.0,
        5 => -1.0,
        6 => 0.5,
        7..=11 => u,
        12..=14 => u * 2.0 - 1.0,
        15 => u * 100.0,
        16 => u * 2000.0 - 1000.0,
        17 => u * 1e-4,
        18 => (u * 16.0).floor(),
        _ => u * 8e3 - 4e3,
    };
    // (Nor is the lower half of its bits an infinity or a NaN, read as a number of 16.)
    f32::from_bits(x.to_bits() & 0xffff_bfff)
}

/// A number too small to be normal is a zero of its sign, read or written.
fn flushed(x: f32) -> f32 {
    if x.is_subnormal() {
        0.0f32.copysign(x)
    } else {
        x
    }
}

fn half_bits(x: f32) -> u32 {
    let b = x.to_bits();
    let (sign, exp, man) = (
        b >> 16 & 0x8000,
        (b >> 23 & 0xff) as i32 - 127,
        b & 0x7f_ffff,
    );
    match exp {
        128 => sign | 0x7c00 | if man != 0 { 0x200 } else { 0 },
        16.. => sign | 0x7bff,
        -14.. => sign | ((exp + 15) as u32) << 10 | man >> 13,
        -24.. => sign | (man | 0x80_0000) >> (-exp - 1) as u32,
        _ => sign,
    }
}

fn half_value(h: u32) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0f32 } else { 1.0 };
    let man = (h & 0x3ff) as f32;
    match h >> 10 & 0x1f {
        0 => sign * man * 2f32.powi(-24),
        31 if man == 0.0 => sign * f32::INFINITY,
        31 => f32::NAN,
        exp => sign * (1.0 + man / 1024.0) * 2f32.powi(exp as i32 - 15),
    }
}

/// One thread of a program.
struct Machine<'a> {
    m: &'a Module,
    seed: u64,
    vals: Vec<u32>,
    memory: HashMap<V, u32>,
    written: Vec<u32>,
    /// How much was written when the numbers left the size the pass takes them to have: two
    /// that are not zero whose product is, or a result past the greatest number.
    outside: Option<usize>,
}

impl Machine<'_> {
    fn run(m: &Module, seed: u64) -> (Vec<u32>, Option<usize>) {
        let mut k = Machine {
            m,
            seed,
            vals: vec![0; m.insts.len()],
            memory: HashMap::new(),
            written: Vec::new(),
            outside: None,
        };
        let (mut at, mut from) = (0, usize::MAX);
        loop {
            let blk = &m.blocks[at];
            let arm = |i: u32| {
                let Op::Phi(arms) = &m.insts[i as usize].op else {
                    unreachable!()
                };
                k.get(
                    arms.iter()
                        .find(|a| a.1 == from)
                        .expect("an arm for each way in")
                        .0,
                )
            };
            let joined: Vec<(u32, u32)> = blk.phis.iter().map(|&i| (i, arm(i))).collect();
            for (i, v) in joined {
                k.vals[i as usize] = v;
            }
            for &i in &blk.body {
                k.vals[i as usize] = k.eval(i);
            }
            from = at;
            at = match blk.term {
                Some(Term::Br(t)) => t,
                Some(Term::CondBr(c, t, f)) => {
                    if k.get(c) != 0 {
                        t
                    } else {
                        f
                    }
                }
                Some(Term::Ret) | None => return (k.written, k.outside),
            };
        }
    }

    fn get(&self, v: V) -> u32 {
        match v {
            V::Inst(i) => self.vals[i as usize],
            V::Const(i) => match self.m.consts[i as usize].1 {
                Const::Int(k) => k as u32,
                Const::Float(b) => b,
                _ => 0,
            },
            _ => 0,
        }
    }

    fn f(&self, v: V) -> f32 {
        flushed(f32::from_bits(self.get(v)))
    }

    fn sized(&mut self, r: f32, x: f32, y: f32, product: bool) {
        if self.outside.is_none()
            && x.is_finite()
            && y.is_finite()
            && (r.is_infinite() || product && x != 0.0 && y != 0.0 && flushed(r) == 0.0)
        {
            self.outside = Some(self.written.len());
        }
    }

    fn eval(&mut self, i: u32) -> u32 {
        let m = self.m;
        let inst = &m.insts[i as usize];
        let float = matches!(m.types[inst.ty.0 as usize], TypeDef::Float);
        match &inst.op {
            Op::Bin(op, a, b) if float => {
                let (x, y) = (self.f(*a), self.f(*b));
                let r = match op {
                    Bin::Add | Bin::ExactAdd => x + y,
                    Bin::Sub => x - y,
                    Bin::Mul | Bin::ExactMul => x * y,
                    _ => x / y,
                };
                let product = matches!(op, Bin::Mul | Bin::ExactMul | Bin::SDiv);
                if !matches!(op, Bin::SDiv) || y != 0.0 {
                    self.sized(r, x, y, product);
                }
                flushed(r).to_bits()
            }
            Op::Bin(op, a, b) => {
                let (x, y) = (self.get(*a), self.get(*b));
                match op {
                    Bin::Add => x.wrapping_add(y),
                    Bin::Sub => x.wrapping_sub(y),
                    Bin::LShr => x >> (y & 31),
                    Bin::And => x & y,
                    Bin::Or => x | y,
                    Bin::Xor => x ^ y,
                    op => unreachable!("{}", op.code()),
                }
            }
            Op::Cast(Cast::Bitcast, v) => self.get(*v),
            Op::Cast(Cast::UiToFp, v) => (self.get(*v) as f32).to_bits(),
            Op::Cast(Cast::SiToFp, v) => (self.get(*v) as i32 as f32).to_bits(),
            &Op::Cmp(p, a, b) if p < pred::EQ => {
                let (x, y) = (self.f(a), self.f(b));
                let un = x.is_nan() || y.is_nan();
                u32::from(match p {
                    pred::OEQ => x == y,
                    pred::OGT => x > y,
                    pred::OGE => x >= y,
                    pred::OLT => x < y,
                    pred::OLE => x <= y,
                    pred::ONE => !un && x != y,
                    pred::ORD => !un,
                    pred::UNO => un,
                    pred::UEQ => un || x == y,
                    pred::UGT => un || x > y,
                    pred::UGE => un || x >= y,
                    pred::ULT => un || x < y,
                    pred::ULE => un || x <= y,
                    _ => un || x != y,
                })
            }
            &Op::Cmp(pred::IULT, a, b) => u32::from(self.get(a) < self.get(b)),
            Op::Select(c, t, f) => self.get(if self.get(*c) != 0 { *t } else { *f }),
            Op::Load(p) => self.memory.get(p).copied().unwrap_or(0),
            Op::Store(p, v) => {
                self.memory.insert(*p, self.get(*v));
                0
            }
            Op::AtomicRmw(Rmw::Xchg, p, v) => self.memory.insert(*p, self.get(*v)).unwrap_or(0),
            Op::Call(f, args) => {
                let code = m.int_value(args[0]).expect("the operation's number");
                self.call(&m.funcs[*f as usize].name, code, args)
            }
            _ => unreachable!("not one of Maker's"),
        }
    }

    fn call(&mut self, name: &str, code: i64, args: &[V]) -> u32 {
        let r = match (name, code) {
            ("dx.op.loadInput.f32", _) => {
                let h = mix(self.seed ^ mix(u64::from(self.get(args[1])) + 0x9e37));
                number(h, self.seed % 3 == 0)
            }
            ("dx.op.storeOutput.f32", _) => {
                self.written.push(self.get(args[4]));
                return 0;
            }
            ("dx.op.unary.f32", _) => {
                let x = self.f(args[1]);
                match code {
                    6 => x.abs(),
                    7 if x.is_nan() => 0.0,
                    7 => x.clamp(0.0, 1.0) + 0.0,
                    12 => x.cos(),
                    13 => x.sin(),
                    21 => x.exp2(),
                    22 => x - x.floor(),
                    23 => x.log2(),
                    24 => x.sqrt(),
                    25 => 1.0 / x.sqrt(),
                    26 => x.round_ties_even(),
                    27 => x.floor(),
                    28 => x.ceil(),
                    29 => x.trunc(),
                    _ => unreachable!("unary {code}"),
                }
            }
            ("dx.op.binary.f32", 35) => self.f(args[1]).max(self.f(args[2])),
            ("dx.op.binary.f32", 36) => self.f(args[1]).min(self.f(args[2])),
            ("dx.op.tertiary.f32", 46) => {
                let (x, y, z) = (self.f(args[1]), self.f(args[2]), self.f(args[3]));
                self.sized(x * y, x, y, true);
                self.sized(x * y + z, x, z, false);
                x.mul_add(y, z)
            }
            ("dx.op.dot2.f32" | "dx.op.dot3.f32", _) => {
                let n = args.len() / 2;
                let pairs: Vec<(f32, f32)> = (1..=n)
                    .map(|k| (self.f(args[k]), self.f(args[k + n])))
                    .collect();
                for &(x, y) in &pairs {
                    self.sized(x * y, x, y, true);
                }
                pairs.iter().map(|(x, y)| x * y).sum()
            }
            ("dx.op.isSpecialFloat.f32", _) => {
                let x = self.f(args[1]);
                return u32::from(match code {
                    8 => x.is_nan(),
                    9 => x.is_infinite(),
                    _ => x.is_finite(),
                });
            }
            ("dx.op.legacyF32ToF16", _) => return half_bits(self.f(args[1])),
            ("dx.op.legacyF16ToF32", _) => half_value(self.get(args[1]) & 0xffff),
            _ => unreachable!("{name}"),
        };
        flushed(r).to_bits()
    }
}

/// How many of the values the program of `seed` writes differ once `change` is done to it.
fn differences(seed: u64, steps: usize, change: impl Fn(&mut Module)) -> (usize, usize) {
    let exact = Maker::new(seed).program(steps);
    let mut new = Maker::new(seed).program(steps);
    change(&mut new);
    let (mut all, mut wrong) = (0, 0);
    for run in 0..12 {
        let (a, outside) = Machine::run(&exact, run);
        let (b, _) = Machine::run(&new, run);
        let n = outside.unwrap_or(a.len());
        assert!(outside.is_some() || a.len() == b.len());
        all += n;
        let nan = |x: u32| f32::from_bits(x).is_nan();
        wrong += a[..n]
            .iter()
            .zip(&b)
            .filter(|&(&x, &y)| x != y && !(nan(x) && nan(y)))
            .count();
    }
    (all, wrong)
}

#[test]
fn random_programs_write_the_same_without_the_guards_that_go() {
    let (mut all, gone) = (0, std::cell::Cell::new(0));
    for seed in 0..1500 {
        let steps = [8, 20, 45][seed as usize % 3];
        let (n, wrong) = differences(seed, steps, |m| {
            let before = m.guarded_products().len();
            m.drop_unneeded_guards();
            m.keep_zero_sums();
            gone.set(gone.get() + before - m.guarded_products().len());
        });
        assert_eq!(wrong, 0, "program {seed} of {steps} steps");
        all += n;
    }
    assert!(all > 100_000, "{all} values");
    assert!(gone.get() > 1500, "{} guards went", gone.get());
}

/// The same programs do tell when a guard goes that a value needs.
#[test]
fn random_programs_need_their_guards() {
    let wrong: usize = (0..200)
        .map(|seed| {
            differences(seed, 20, |m| {
                for g in m.guarded_products() {
                    m.insts[g.select as usize].op = Op::Bin(Bin::ExactMul, g.a, g.b);
                }
            })
            .1
        })
        .sum();
    assert!(wrong > 100, "{wrong} values differ");
}

/// The guards left in what `make` writes, and the additions of a zero.
fn left(make: impl Fn(&mut Maker) -> V) -> (Vec<usize>, usize) {
    let mut k = Maker::new(1);
    let v = make(&mut k);
    k.write(v);
    k.m.terminate(k.b, Term::Ret);
    k.m.drop_unneeded_guards();
    let sites = k.m.guarded_products();
    let asks = sites.iter().map(|g| {
        let mut atoms = Vec::new();
        let Op::Select(c, ..) = k.m.insts[g.select as usize].op else {
            unreachable!()
        };
        k.m.guard_atoms(c, &mut atoms);
        atoms.len()
    });
    let asks = asks.collect();
    k.m.keep_zero_sums();
    (asks, k.m.precise.len())
}

#[test]
fn a_guard_stays_where_a_factor_can_be_infinite() {
    // Two numbers read: neither is, and what is written is `+0` as on the console.
    assert_eq!(
        left(|k| {
            let (a, b) = (k.read(), k.read());
            k.legacy(a, b)
        }),
        (vec![], 1)
    );
    // The reciprocal of one: only the other factor's zero counts, and its sign.
    let over = |k: &mut Maker| {
        let (a, b) = (k.read(), k.read());
        let r = k.rcp(b);
        (a, r)
    };
    assert_eq!(
        left(|k| {
            let (a, r) = over(k);
            k.legacy(a, r)
        })
        .0,
        vec![2]
    );
    assert_eq!(
        left(|k| {
            let (a, r) = over(k);
            let p = k.legacy(a, r);
            let one = k.k(1.0);
            k.bin(Bin::Add, p, one)
        }),
        (vec![1], 0)
    );
    // Behind the test of what it is made of it is a number.
    assert_eq!(
        left(|k| {
            let (a, b) = (k.read(), k.read());
            let (r, zero, one) = (k.rcp(b), k.k(0.0), k.k(1.0));
            let c = k.m.cmp(k.b, pred::OEQ, b, zero);
            let r = k.choose(c, zero, r);
            let p = k.legacy(a, r);
            k.bin(Bin::Add, p, one)
        }),
        (vec![], 0)
    );
    // `n / 127.5 - 1` steps over zero, `n / 255 - 1` lands on it.
    let stepped = |scale: f32| {
        left(|k| {
            let (a, b) = (k.read(), k.read());
            let (float, mask, one, minus) = (k.m.float(), k.m.i32(255), k.k(1.0), k.k(-1.0));
            let x = k.bits(b);
            let n = k.bin(Bin::And, x, mask);
            let n = k.m.cast(k.b, Cast::UiToFp, n, float);
            let scale = k.k(scale);
            let x = k.call("dx.op.tertiary.f32", 46, &[n, scale, minus]);
            let r = k.rcp(x);
            let p = k.legacy(a, r);
            k.bin(Bin::Add, p, one)
        })
    };
    assert_eq!(stepped(1.0 / 127.5), (vec![], 0));
    assert_eq!(stepped(1.0 / 255.0), (vec![1], 0));
}

#[test]
fn a_unit_vector_needs_no_guard() {
    let unit = |plain: bool| {
        left(|k| {
            let v = [k.read(), k.read(), k.read()];
            let mut sum = k.k(0.0);
            for x in v {
                sum = k.call("dx.op.tertiary.f32", 46, &[x, x, sum]);
            }
            let r = k.unary(25, sum);
            let last = if plain { k.bin(Bin::Mul, v[2], r) } else { k.legacy(v[2], r) };
            let n = [k.legacy(v[0], r), k.legacy(v[1], r), last];
            let s = k.bin(Bin::Add, n[0], n[1]);
            k.bin(Bin::Add, s, n[2])
        })
        .0
    };
    assert_eq!(unit(false), vec![]);
    // One part made by a plain product: of a zero vector it is a NaN, and stays one.
    // (One of the two asks for both factors: that makes the sign of a zero sum right.)
    assert_eq!(unit(true), vec![2, 1]);
}
