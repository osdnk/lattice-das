//! Systematic RS over F_q on 0..L. For x >= M, f(x) = post[x] · Σ_j w_j d_j / (x - j):
//! one length-L convolution against 1/t, exact over Z in three NTT primes, then CRT.

use std::cell::RefCell;

use incomplete_rexl::{
    eltwise_mult_mod, eltwise_reduce_mod, inverse_mod, multiply_mod, ntt_forward_in_place,
    ntt_inverse_in_place, pow_mod,
};

use super::{num_threads, run_all};
use crate::config::Config;

const P: [u64; 3] = [4398054899713, 4398205894657, 4398222671873];
const MAX_NTT: usize = 1 << 22;

fn is_prime(n: u64) -> bool {
    const WIT: [u64; 12] = [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37];
    if WIT.contains(&n) {
        return true;
    }
    if n < 2 || WIT.iter().any(|&a| n.is_multiple_of(a)) {
        return false;
    }
    let r = (n - 1).trailing_zeros();
    let d = (n - 1) >> r;
    WIT.iter().all(|&a| {
        let mut x = pow_mod(a, d, n);
        x == 1
            || x == n - 1
            || (1..r).any(|_| {
                x = multiply_mod(x, x, n);
                x == n - 1
            })
    })
}

fn factorials(n: usize, q: u64) -> (Vec<u64>, Vec<u64>) {
    let mut fact = vec![1u64; n];
    for k in 1..n {
        fact[k] = multiply_mod(fact[k - 1], k as u64, q);
    }
    let mut inv_fact = vec![1u64; n];
    inv_fact[n - 1] = inverse_mod(fact[n - 1], q);
    for k in (1..n).rev() {
        inv_fact[k - 1] = multiply_mod(inv_fact[k], k as u64, q);
    }
    (fact, inv_fact)
}

/// `x -> x·y mod m` for a fixed `y < m < 2^50`, with `pc = ⌊y·2^64/m⌋`.
#[derive(Clone, Copy)]
struct Shoup {
    y: u64,
    pc: u64,
    m: u64,
}

impl Shoup {
    fn new(y: u64, m: u64) -> Self {
        Shoup { y, pc: (((y as u128) << 64) / m as u128) as u64, m }
    }

    #[inline(always)]
    fn mul(self, x: u64) -> u64 {
        let qe = ((x as u128 * self.pc as u128) >> 64) as u64;
        let r = x.wrapping_mul(self.y).wrapping_sub(qe.wrapping_mul(self.m));
        r.min(r.wrapping_sub(self.m))
    }
}

#[inline(always)]
fn add(a: u64, b: u64, m: u64) -> u64 {
    let s = a + b;
    s.min(s.wrapping_sub(m))
}

#[inline(always)]
fn sub(a: u64, b: u64, m: u64) -> u64 {
    let d = a.wrapping_sub(b);
    d.min(d.wrapping_add(m))
}

/// Garner: X = r0 + p0·d1 + p0·p1·d2, returned mod q.
struct Crt {
    q: u64,
    inv01: Shoup,
    inv02: Shoup,
    inv12: Shoup,
    one: Shoup,
    p0: Shoup,
    p01: Shoup,
    ifma: bool,
}

impl Crt {
    fn new(q: u64) -> Self {
        let inv = |a: u64, m: u64| Shoup::new(inverse_mod(a % m, m), m);
        Crt {
            q,
            inv01: inv(P[0], P[1]),
            inv02: inv(P[0], P[2]),
            inv12: inv(P[1], P[2]),
            one: Shoup::new(1, q),
            p0: Shoup::new(P[0] % q, q),
            p01: Shoup::new((P[0] as u128 * P[1] as u128 % q as u128) as u64, q),
            #[cfg(target_arch = "x86_64")]
            ifma: is_x86_feature_detected!("avx512ifma"),
            #[cfg(not(target_arch = "x86_64"))]
            ifma: false,
        }
    }

    #[inline(always)]
    fn to_q(&self, r0: u64, r1: u64, r2: u64) -> u64 {
        let d1 = self.inv01.mul(sub(r1, r0, P[1]));
        let d2 = self.inv12.mul(sub(self.inv02.mul(sub(r2, r0, P[2])), d1, P[2]));
        add(add(self.one.mul(r0), self.p0.mul(d1), self.q), self.p01.mul(d2), self.q)
    }

    fn to_q_scalar(&self, out: &mut [u64], [r0, r1, r2]: [&[u64]; 3]) {
        for (k, o) in out.iter_mut().enumerate() {
            *o = self.to_q(r0[k], r1[k], r2[k]);
        }
    }

    fn to_q_into(&self, out: &mut [u64], r: [&[u64]; 3]) {
        #[cfg(target_arch = "x86_64")]
        if self.ifma {
            return unsafe { self.to_q_ifma(out, r) };
        }
        self.to_q_scalar(out, r)
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx512f,avx512ifma")]
    unsafe fn to_q_ifma(&self, out: &mut [u64], r: [&[u64]; 3]) {
        use std::arch::x86_64::*;
        let z = _mm512_setzero_si512();
        let mask = _mm512_set1_epi64(((1u64 << 52) - 1) as i64);
        let s = |x: u64| _mm512_set1_epi64(x as i64);
        let wide = |c: Shoup| (s(c.y), s(c.pc >> 12), s(c.m));
        let mul = |x: __m512i, (y, pc, m): (__m512i, __m512i, __m512i)| {
            let qe = _mm512_madd52hi_epu64(z, x, pc);
            let r = _mm512_and_si512(
                _mm512_sub_epi64(_mm512_madd52lo_epu64(z, x, y), _mm512_madd52lo_epu64(z, qe, m)),
                mask,
            );
            _mm512_min_epu64(r, _mm512_sub_epi64(r, m))
        };
        let add = |a: __m512i, b: __m512i, m: __m512i| {
            let t = _mm512_add_epi64(a, b);
            _mm512_min_epu64(t, _mm512_sub_epi64(t, m))
        };
        let sub = |a: __m512i, b: __m512i, m: __m512i| {
            let d = _mm512_sub_epi64(a, b);
            _mm512_min_epu64(d, _mm512_add_epi64(d, m))
        };
        let (p1, p2, q) = (s(P[1]), s(P[2]), s(self.q));
        let (inv01, inv02, inv12) = (wide(self.inv01), wide(self.inv02), wide(self.inv12));
        let (one, p0, p01) = (wide(self.one), wide(self.p0), wide(self.p01));
        let n = out.len() & !7;
        let ld = |v: &[u64], k: usize| _mm512_loadu_si512(v.as_ptr().add(k) as *const _);
        for k in (0..n).step_by(8) {
            let (a0, a1, a2) = (ld(r[0], k), ld(r[1], k), ld(r[2], k));
            let d1 = mul(sub(a1, a0, p1), inv01);
            let d2 = mul(sub(mul(sub(a2, a0, p2), inv02), d1, p2), inv12);
            let o = add(add(mul(a0, one), mul(d1, p0), q), mul(d2, p01), q);
            _mm512_storeu_si512(out.as_mut_ptr().add(k) as *mut _, o);
        }
        self.to_q_scalar(&mut out[n..], r.map(|v| &v[n..]));
    }
}

#[derive(Default)]
struct Scratch {
    a: Vec<u64>,
    b: Vec<u64>,
    r: [Vec<u64>; 3],
}

impl Scratch {
    fn fit(&mut self, m: usize, l: usize) {
        if (self.a.len(), self.b.len()) != (m, l) {
            *self = Scratch { a: vec![0; m], b: vec![0; l], r: std::array::from_fn(|_| vec![0; l]) };
        }
    }
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::default();
}

pub struct RsCode {
    q: u64,
    m: usize,
    l: usize,
    w: Vec<u64>,
    post: Vec<u64>,
    kern: [Vec<u64>; 3],
    crt: Crt,
}

impl RsCode {
    pub fn new(cfg: &Config) -> Self {
        let (q, m, l) = (cfg.q, cfg.m(), cfg.l());
        assert!(q < 1 << 50 && is_prime(q), "q = {q} is not a prime < 2^50");
        assert!(0 < m && m <= l && l.is_power_of_two() && l <= MAX_NTT, "m = {m}, l = {l}");
        assert!((l as u64) < q, "l = {l} points do not fit F_{q}");
        let prod = P.iter().map(|&p| p as u128).product::<u128>();
        assert!(
            (m as u128) * (q as u128 - 1).pow(2) < prod,
            "RNS product 2^{:.1} is too small for M (q-1)^2 at q = {q}, M = {m}",
            (prod as f64).log2()
        );

        let (fact, inv_fact) = factorials(l, q);
        let w = (0..m)
            .map(|j| {
                let x = multiply_mod(inv_fact[j], inv_fact[m - 1 - j], q);
                if (m - 1 - j) & 1 == 1 { q - x } else { x }
            })
            .collect();
        let post = (m..l).map(|x| multiply_mod(fact[x], inv_fact[x - m], q)).collect();
        let inv: Vec<u64> =
            (0..l).map(|t| if t == 0 { 0 } else { multiply_mod(fact[t - 1], inv_fact[t], q) }).collect();
        let kern = std::array::from_fn(|i| {
            let mut k = vec![0u64; l];
            eltwise_reduce_mod(&mut k, &inv, P[i]);
            ntt_forward_in_place(&mut k, l, P[i]);
            k
        });
        RsCode { q, m, l, w, post, kern, crt: Crt::new(q) }
    }

    pub fn encode_row(&self, out: &mut [u64], data: &[u64]) {
        SCRATCH.with_borrow_mut(|s| self.encode_row_with(s, out, data))
    }

    fn encode_row_with(&self, s: &mut Scratch, out: &mut [u64], data: &[u64]) {
        let (q, m, l) = (self.q, self.m, self.l);
        assert_eq!((data.len(), out.len()), (m, l), "row shape");
        s.fit(m, l);
        out[..m].copy_from_slice(data);
        eltwise_mult_mod(&mut s.a, data, &self.w, q);
        for (i, &p) in P.iter().enumerate() {
            eltwise_reduce_mod(&mut s.b[..m], &s.a, p);
            s.b[m..].fill(0);
            ntt_forward_in_place(&mut s.b, l, p);
            eltwise_mult_mod(&mut s.r[i], &s.b, &self.kern[i], p);
            ntt_inverse_in_place(&mut s.r[i], l, p);
        }
        let [r0, r1, r2] = &s.r;
        self.crt.to_q_into(&mut s.b[m..], [&r0[m..], &r1[m..], &r2[m..]]);
        eltwise_mult_mod(&mut out[m..], &s.b[m..], &self.post, q);
    }

    pub fn encode_table(&self, data: &[u64], rows: usize) -> Vec<u64> {
        let (m, l) = (self.m, self.l);
        assert_eq!(data.len(), rows * m, "table shape");
        let mut cw = vec![0u64; rows * l];
        let stride = rows.div_ceil(num_threads()).max(1);
        run_all(cw.chunks_mut(stride * l).enumerate().map(|(ci, band)| {
            let lo = ci * stride;
            move || {
                for (i, out) in band.chunks_mut(l).enumerate() {
                    self.encode_row(out, &data[(lo + i) * m..(lo + i + 1) * m]);
                }
            }
        }));
        cw
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sampler::{sample_data, splitmix};

    const FOREIGN_Q: u64 = 274877906837;

    fn config(m_log: u32, q: u64, rows: usize) -> Config {
        Config { q, m_log, rows, ..Config::default() }
    }

    fn eval_interpolant(d: &[u64], x: u64, q: u64) -> u64 {
        let m = d.len();
        let (_, inv_fact) = factorials(m, q);
        let (mut num, mut den) = (0u64, 0u64);
        for (j, &dj) in d.iter().enumerate() {
            let mut wj = multiply_mod(inv_fact[j], inv_fact[m - 1 - j], q);
            if (m - 1 - j) & 1 == 1 {
                wj = q - wj;
            }
            let t = multiply_mod(wj, inverse_mod(sub(x % q, j as u64, q), q), q);
            num = add(num, multiply_mod(t, dj, q), q);
            den = add(den, t, q);
        }
        multiply_mod(num, inverse_mod(den, q), q)
    }

    fn check_systematic_and_parity(cfg: &Config, seed: u64) {
        let (q, m, l, rows) = (cfg.q, cfg.m(), cfg.l(), cfg.rows);
        let data = sample_data(cfg, seed);
        let cw = RsCode::new(cfg).encode_table(&data, rows);
        assert!(cw.iter().all(|&c| c < q), "symbol outside F_q");
        for i in 0..rows {
            let sys = &cw[i * l..i * l + m];
            assert_eq!(sys, &data[i * m..i * m + m]);
            for x in m..l {
                assert_eq!(cw[i * l + x], eval_interpolant(sys, x as u64, q), "row {i} point {x}");
            }
        }
    }

    fn check_crt(q: u64, n: usize, seed: u64) {
        let crt = Crt::new(q);
        let prod = P.iter().map(|&p| p as u128).product::<u128>();
        let mut st = seed;
        let xs: Vec<u128> = (0..n)
            .map(|_| ((splitmix(&mut st) as u128) << 64 | splitmix(&mut st) as u128) % prod)
            .collect();
        let r: [Vec<u64>; 3] = std::array::from_fn(|i| xs.iter().map(|&x| (x % P[i] as u128) as u64).collect());
        let r = [&r[0][..], &r[1][..], &r[2][..]];
        let mut scalar = vec![0u64; n];
        crt.to_q_scalar(&mut scalar, r);
        assert!(scalar.iter().zip(&xs).all(|(&o, &x)| o as u128 == x % q as u128));
        #[cfg(target_arch = "x86_64")]
        if crt.ifma {
            let mut ifma = vec![0u64; n];
            unsafe { crt.to_q_ifma(&mut ifma, r) };
            assert_eq!(ifma, scalar);
        }
    }

    #[test]
    fn rns_primes_are_the_first_three_above_2_42() {
        let first: Vec<u64> =
            ((1u64 << 19)..).map(|k| k << 23 | 1).filter(|&p| is_prime(p)).take(3).collect();
        assert_eq!(first, P);
    }

    #[test]
    fn test_encode_matches_interpolant() {
        check_systematic_and_parity(&config(7, Config::default().q, 3), 0x1234);
    }

    #[test]
    fn test_codeword_is_rs() {
        check_systematic_and_parity(&config(6, Config::default().q, 1), 0xBEEF);
    }

    #[test]
    fn test_encode_over_a_foreign_field() {
        check_systematic_and_parity(&config(6, FOREIGN_Q, 3), 0x5EED);
    }

    #[test]
    fn test_parity_points_at_full_size() {
        let cfg = Config { rows: 2, ..Config::default() };
        let (q, m, l) = (cfg.q, cfg.m(), cfg.l());
        let data = sample_data(&cfg, 0x01D);
        let cw = RsCode::new(&cfg).encode_table(&data, cfg.rows);
        for (i, row) in cw.chunks(l).enumerate() {
            assert_eq!(&row[..m], &data[i * m..(i + 1) * m]);
            for x in [m, m + 1, m + 77, 3 * m / 2, l - 2, l - 1] {
                assert_eq!(row[x], eval_interpolant(&row[..m], x as u64, q), "row {i} point {x}");
            }
        }
    }

    #[test]
    fn test_crt_scalar_matches_ifma() {
        check_crt(Config::default().q, 1003, 0xC47);
        check_crt(FOREIGN_Q, 1003, 0xC48);
    }

    #[test]
    #[ignore]
    fn bench_encode_row() {
        use std::hint::black_box;
        use std::time::Instant;
        let cfg = Config { rows: 256, ..Config::default() };
        let (m, l, rows) = (cfg.m(), cfg.l(), cfg.rows);
        let data = sample_data(&cfg, 7);
        let code = RsCode::new(&cfg);
        let mut out = vec![0u64; l];
        code.encode_row(&mut out, &data[..m]);
        let t = Instant::now();
        for d in data.chunks(m) {
            code.encode_row(&mut out, black_box(d));
        }
        let us = t.elapsed().as_secs_f64() * 1e6 / rows as f64;
        println!("M = {m}, L = {l}, {rows} rows, one thread, ifma = {}: {us:.1} us per row", code.crt.ifma);
    }
}
