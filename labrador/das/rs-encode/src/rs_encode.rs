use std::cell::Cell;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use incomplete_rexl::{
    eltwise_fma_mod, eltwise_mult_mod, eltwise_reduce_mod, eltwise_sub_mod, inverse_mod,
    multiply_mod, ntt_forward_in_place, ntt_inverse_in_place, pow_mod,
};

const MIN_PRIME: u64 = 1 << 42;
static PRIMES: LazyLock<[u64; 3]> = LazyLock::new(find_rns_primes);

const MAX_CONV: usize = 1 << 22;

fn miller_rabin(n: u64) -> bool {
    const WIT: [u64; 12] = [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37];
    if WIT.contains(&n) {
        return true;
    }
    if n < 2 || WIT.iter().any(|&a| n % a == 0) {
        return false;
    }
    let (mut d, mut r) = (n - 1, 0u32);
    while d & 1 == 0 {
        d >>= 1;
        r += 1;
    }
    WIT.iter().all(|&a| {
        let mut x = pow_mod(a, d, n);
        if x == 1 || x == n - 1 {
            return true;
        }
        (1..r).any(|_| {
            x = multiply_mod(x, x, n);
            x == n - 1
        })
    })
}

fn find_rns_primes() -> [u64; 3] {
    const STEP: u64 = 1 << 23;
    let mut k = MIN_PRIME / STEP;
    let mut found = [0u64; 3];
    let mut n = 0;
    while n < 3 {
        let p = k * STEP + 1;
        if miller_rabin(p) {
            found[n] = p;
            n += 1;
        }
        k += 1;
    }
    let log2_prod: f64 = found.iter().map(|&p| (p as f64).log2()).sum();
    println!("RNS primes: {found:?},  product ~ 2^{log2_prod:.1}");
    assert!(found.iter().all(|&p| p < (1 << 51)));
    found
}

#[inline(always)]
fn mq<const Q: u64>(a: u64, b: u64) -> u64 {
    multiply_mod(a, b, Q)
}
#[inline(always)]
fn sq<const Q: u64>(a: u64, b: u64) -> u64 {
    if a >= b {
        a - b
    } else {
        a + Q - b
    }
}

fn factorials<const Q: u64>(n: usize) -> (Vec<u64>, Vec<u64>) {
    let mut fact = vec![1u64; n];
    for k in 1..n {
        fact[k] = mq::<Q>(fact[k - 1], k as u64);
    }
    let mut inv_fact = vec![1u64; n];
    inv_fact[n - 1] = inverse_mod(fact[n - 1], Q);
    for k in (1..n).rev() {
        inv_fact[k - 1] = mq::<Q>(inv_fact[k], k as u64);
    }
    (fact, inv_fact)
}

struct Crt<const Q: u64> {
    p: [u64; 3],
    inv01: u64,
    inv02: u64,
    inv12: u64,
    inv_pc: [u64; 3],
    p_q: [u64; 2],
    p_pc: [u64; 2],
}

#[inline(always)]
fn shoup(y: u64, m: u64) -> u64 {
    (((y as u128) << 64) / m as u128) as u64
}
#[inline(always)]
fn mulmod_pc(x: u64, y: u64, y_pc: u64, m: u64) -> u64 {
    let q = ((x as u128 * y_pc as u128) >> 64) as u64;
    let r = x.wrapping_mul(y).wrapping_sub(q.wrapping_mul(m));
    if r >= m {
        r - m
    } else {
        r
    }
}
#[inline(always)]
fn addmod(a: u64, b: u64, m: u64) -> u64 {
    let s = a + b;
    if s >= m {
        s - m
    } else {
        s
    }
}

impl<const Q: u64> Crt<Q> {
    fn new(p: [u64; 3]) -> Self {
        assert!(p[0] < p[1] && p[1] < p[2], "primes must be ascending");
        let inv01 = inverse_mod(p[0] % p[1], p[1]);
        let inv02 = inverse_mod(p[0] % p[2], p[2]);
        let inv12 = inverse_mod(p[1] % p[2], p[2]);
        let p_q = [p[0] % Q, p[1] % Q];
        Crt {
            p,
            inv01,
            inv02,
            inv12,
            inv_pc: [shoup(inv01, p[1]), shoup(inv02, p[2]), shoup(inv12, p[2])],
            p_q,
            p_pc: [shoup(p_q[0], Q), shoup(p_q[1], Q)],
        }
    }

    fn to_q_into(&self, out: &mut [u64], r0: &[u64], r1: &[u64], r2: &[u64]) {
        for k in 0..out.len() {
            out[k] = self.to_q(r0[k], r1[k], r2[k]);
        }
    }

    #[inline(always)]
    fn to_q(&self, r0: u64, r1: u64, r2: u64) -> u64 {
        let (p1, p2) = (self.p[1], self.p[2]);
        let sub = |a: u64, b: u64, p: u64| if a >= b { a - b } else { a + p - b };
        let d1 = mulmod_pc(sub(r1, r0, p1), self.inv01, self.inv_pc[0], p1);
        let t = sub(mulmod_pc(sub(r2, r0, p2), self.inv02, self.inv_pc[1], p2), d1, p2);
        let d2 = mulmod_pc(t, self.inv12, self.inv_pc[2], p2);
        let inner = addmod(d1 % Q, mulmod_pc(d2, self.p_q[1], self.p_pc[1], Q), Q);
        addmod(r0 % Q, mulmod_pc(inner, self.p_q[0], self.p_pc[0], Q), Q)
    }
}


struct Ctx<const Q: u64> {
    crt: Crt<Q>,
    fact: Vec<u64>,
    inv_fact: Vec<u64>,
    conv1_n: usize,
    conv2_n: usize,
    ntt_einv: [Vec<u64>; 3],
    ntt_e: [Vec<u64>; 3],
    m: usize,
    l: usize,
}

impl<const Q: u64> Ctx<Q> {
    fn build(m: usize, l: usize) -> Self {
        let conv1_n = (2 * m).next_power_of_two();
        let conv2_n = (m + l).next_power_of_two();

        let (fact, inv_fact) = factorials::<Q>(l);

        let e: Vec<u64> = (0..l).map(|t| inv_fact[t]).collect();
        let einv: Vec<u64> = (0..m)
            .map(|t| if t & 1 == 0 { inv_fact[t] } else { sq::<Q>(0, inv_fact[t]) })
            .collect();

        let ntt_einv = std::array::from_fn(|i| forward_padded(&einv, conv1_n, PRIMES[i]));
        let ntt_e = std::array::from_fn(|i| forward_padded(&e, conv2_n, PRIMES[i]));

        Ctx {
            crt: Crt::new(*PRIMES),
            fact,
            inv_fact,
            conv1_n,
            conv2_n,
            ntt_einv,
            ntt_e,
            m,
            l,
        }
    }
}

fn forward_padded(src: &[u64], n: usize, p: u64) -> Vec<u64> {
    let mut buf = vec![0u64; n];
    for (d, &s) in buf.iter_mut().zip(src) {
        *d = s % p;
    }
    ntt_forward_in_place(&mut buf, n, p);
    buf
}

fn rns_convolve<const Q: u64>(
    out: &mut [u64],
    src: &[u64],
    ntt_other: &[Vec<u64>; 3],
    size: usize,
    crt: &Crt<Q>,
) {
    let res: [Vec<u64>; 3] = std::array::from_fn(|i| {
        let mut buf = vec![0u64; size];
        eltwise_reduce_mod(&mut buf[..src.len()], src, PRIMES[i]);
        ntt_forward_in_place(&mut buf, size, PRIMES[i]);
        let op1 = unsafe { std::slice::from_raw_parts(buf.as_ptr(), size) };
        eltwise_mult_mod(&mut buf, op1, &ntt_other[i], PRIMES[i]);
        ntt_inverse_in_place(&mut buf, size, PRIMES[i]);
        buf
    });
    let n = out.len();
    crt.to_q_into(out, &res[0][..n], &res[1][..n], &res[2][..n]);
}

pub struct RsCode<const Q: u64> {
    ctx: Ctx<Q>,
}

impl<const Q: u64> RsCode<Q> {
    pub fn new(m: usize, l: usize) -> Self {
        assert!(Q > 2 && Q & 1 == 1 && Q < (1 << 62), "Q = {Q} is not an odd modulus < 2^62");
        assert!(miller_rabin(Q), "Q = {Q} is not prime");
        assert!(0 < m && m <= l, "need 0 < m <= l, got m = {m}, l = {l}");
        assert!(l as u128 <= Q as u128, "l = {l} does not fit F_{Q}");

        let prod = PRIMES.iter().fold(1u128, |a, &p| a * p as u128);
        let bound = (Q as u128 - 1).checked_pow(2).and_then(|s| s.checked_mul(l as u128));
        assert!(
            bound.is_some_and(|b| prod > b),
            "RNS product 2^{:.1} is too small for l (Q-1)^2 at Q = {Q}, l = {l}",
            (prod as f64).log2()
        );

        let conv_n = (2 * m).next_power_of_two().max((m + l).next_power_of_two());
        assert!(conv_n <= MAX_CONV, "convolution length {conv_n} exceeds {MAX_CONV}");

        RsCode { ctx: Ctx::build(m, l) }
    }

    pub fn max_symbol() -> u64 {
        Q.min(PRIMES[0])
    }

    pub fn encode_row(&self, out: &mut [u64], data: &[u64]) {
        let (m, l) = (self.ctx.m, self.ctx.l);
        assert_eq!((data.len(), out.len()), (m, l), "row shape");

        let mut cval = vec![0u64; m];
        eltwise_mult_mod(&mut cval, data, &self.ctx.inv_fact[..m], Q);
        let mut b = vec![0u64; m];
        rns_convolve(&mut b, &cval, &self.ctx.ntt_einv, self.ctx.conv1_n, &self.ctx.crt);

        let mut v = vec![0u64; l];
        rns_convolve(&mut v, &b, &self.ctx.ntt_e, self.ctx.conv2_n, &self.ctx.crt);
        eltwise_mult_mod(out, &self.ctx.fact[..l], &v, Q);
    }

    pub fn encode_table(&self, data: &[u64], rows: usize) -> Vec<u64> {
        let (m, l) = (self.ctx.m, self.ctx.l);
        assert_eq!(data.len(), rows * m, "table shape");
        let mut cw = vec![0u64; rows * l];
        let stride = rows.div_ceil(num_threads()).max(1);
        std::thread::scope(|s| {
            for (ci, band) in cw.chunks_mut(stride * l).enumerate() {
                let lo = ci * stride;
                s.spawn(move || {
                    for (i, out) in band.chunks_mut(l).enumerate() {
                        self.encode_row(out, &data[(lo + i) * m..(lo + i + 1) * m]);
                    }
                });
            }
        });
        cw
    }
}

pub(crate) fn num_threads() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(8)
}

#[inline]
fn mul_into<const Q: u64>(dst: &mut [u64], rhs: &[u64]) {
    let op1 = unsafe { std::slice::from_raw_parts(dst.as_ptr(), dst.len()) };
    eltwise_mult_mod(dst, op1, rhs, Q);
}

#[inline]
fn square<const Q: u64>(dst: &mut [u64]) {
    let (p, n) = (dst.as_ptr(), dst.len());
    let op = unsafe { std::slice::from_raw_parts(p, n) };
    eltwise_mult_mod(dst, op, op, Q);
}

fn vec_pow<const Q: u64>(base: &[u64], mut e: u64) -> Vec<u64> {
    let mut acc = vec![1u64; base.len()];
    let mut b = base.to_vec();
    while e > 0 {
        if e & 1 == 1 {
            mul_into::<Q>(&mut acc, &b);
        }
        e >>= 1;
        if e > 0 {
            square::<Q>(&mut b);
        }
    }
    acc
}

fn batch_inverse_scalar<const Q: u64>(a: &mut [u64]) {
    let n = a.len();
    let mut pref = vec![1u64; n + 1];
    for i in 0..n {
        pref[i + 1] = mq::<Q>(pref[i], a[i]);
    }
    let mut acc = inverse_mod(pref[n], Q);
    for i in (0..n).rev() {
        let ai = a[i];
        a[i] = mq::<Q>(acc, pref[i]);
        acc = mq::<Q>(acc, ai);
    }
}

fn batch_inverse<const Q: u64>(a: &mut [u64]) {
    const W: usize = 1 << 12;
    let n = a.len();
    if n < W || n % W != 0 {
        return batch_inverse_scalar::<Q>(a);
    }
    let blocks = n / W;
    let mut pref = vec![0u64; n];
    let mut p = vec![1u64; W];
    for r in 0..blocks {
        pref[r * W..(r + 1) * W].copy_from_slice(&p);
        mul_into::<Q>(&mut p, &a[r * W..(r + 1) * W]);
    }
    batch_inverse_scalar::<Q>(&mut p);
    let mut tmp = vec![0u64; W];
    for r in (0..blocks).rev() {
        let block = r * W..(r + 1) * W;
        eltwise_mult_mod(&mut tmp, &p, &pref[block.clone()], Q);
        mul_into::<Q>(&mut p, &a[block.clone()]);
        a[block].copy_from_slice(&tmp);
    }
}

#[inline(always)]
fn lap(t: &Instant, label: &str) {
    println!("    {label:<20} {:>7.2} ms", t.elapsed().as_secs_f64() * 1e3);
}

pub struct WeightCtx<const Q: u64> {
    ell: usize,
    m: usize,
    v: Vec<u64>,
    pow_table: Vec<u64>,
    idx: Vec<u64>,
    spent: Cell<Duration>,
}

impl<const Q: u64> WeightCtx<Q> {
    pub fn new(ell: usize, m: usize) -> Self {
        let t = Instant::now();
        let (_, inv_fact) = factorials::<Q>(ell);
        let mut v = vec![0u64; ell];
        for (i, vi) in v.iter_mut().enumerate() {
            let x = mq::<Q>(inv_fact[i], inv_fact[ell - 1 - i]);
            *vi = if (ell - 1 - i) & 1 == 1 { Q - x } else { x };
        }
        lap(&t, "v_i (+ factorials)");

        let t = Instant::now();
        let idx: Vec<u64> = (0..ell as u64).collect();
        let pow_table = vec_pow::<Q>(&idx, (ell - m) as u64);
        lap(&t, "pow_table i^(l-m)");

        WeightCtx { ell, m, v, pow_table, idx, spent: Cell::new(Duration::ZERO) }
    }

    pub fn fold_time(&self) -> Duration {
        self.spent.get()
    }

    pub fn fold(&self, rho: u64) -> Vec<u64> {
        let entered = Instant::now();
        let (ell, m) = (self.ell, self.m);
        let zeros = vec![0u64; ell];
        let ones = vec![1u64; ell];

        let t = Instant::now();
        let mut base = vec![0u64; ell];
        eltwise_fma_mod(&mut base, &self.idx, rho, &zeros, Q);
        let mut numer = vec![0u64; ell];
        eltwise_fma_mod(&mut numer, &self.pow_table, pow_mod(rho, (ell - m) as u64, Q), &zeros, Q);
        lap(&t, "base, numer (scaled)");

        let t = Instant::now();
        {
            let src = unsafe { std::slice::from_raw_parts(numer.as_ptr(), ell) };
            eltwise_sub_mod(&mut numer, src, &ones, Q);
        }
        let mut denom = vec![0u64; ell];
        eltwise_sub_mod(&mut denom, &base, &ones, Q);
        lap(&t, "numer/denom - 1");

        let degenerate = (ell - m) as u64 % Q;
        let fixups: Vec<usize> = (0..ell).filter(|&i| denom[i] == 0).collect();
        for &i in &fixups {
            denom[i] = 1;
        }

        let t = Instant::now();
        batch_inverse::<Q>(&mut denom);
        lap(&t, "batch_inverse");

        let t = Instant::now();
        let mut r = vec![0u64; ell];
        eltwise_mult_mod(&mut r, &numer, &denom, Q);
        for &i in &fixups {
            r[i] = degenerate;
        }
        let mut h = vec![0u64; ell];
        eltwise_mult_mod(&mut h, &self.v, &r, Q);
        lap(&t, "R, h = v*R");
        self.spent.set(self.spent.get() + entered.elapsed());
        h
    }
}

#[cfg(test)]
fn eval_interpolant<const Q: u64>(d: &[u64], x: u64, inv_fact: &[u64]) -> u64 {
    let m = d.len();
    let diff: Vec<u64> = (0..m).map(|j| sq::<Q>(x % Q, j as u64 % Q)).collect();
    let mut pref = vec![1u64; m + 1];
    for j in 0..m {
        pref[j + 1] = mq::<Q>(pref[j], diff[j]);
    }
    let mut inv = inverse_mod(pref[m], Q);
    let mut invdiff = vec![0u64; m];
    for j in (0..m).rev() {
        invdiff[j] = mq::<Q>(inv, pref[j]);
        inv = mq::<Q>(inv, diff[j]);
    }
    let mut num = 0u64;
    let mut den = 0u64;
    for j in 0..m {
        let mut wj = mq::<Q>(inv_fact[j], inv_fact[m - 1 - j]);
        if (m - 1 - j) & 1 == 1 {
            wj = sq::<Q>(0, wj);
        }
        let t = mq::<Q>(wj, invdiff[j]);
        num = (num + mq::<Q>(t, d[j])) % Q;
        den = (den + t) % Q;
    }
    mq::<Q>(num, inverse_mod(den, Q))
}



#[cfg(test)]
fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E3779B97F4A7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

#[cfg(test)]
fn rand_table<const Q: u64>(rows: usize, m: usize, seed: u64) -> Vec<u64> {
    let (mut st, bound) = (seed, RsCode::<Q>::max_symbol());
    (0..rows * m).map(|_| splitmix(&mut st) % bound).collect()
}

#[cfg(test)]
pub(crate) fn encoded_table<const Q: u64>(rows: usize, m: usize, l: usize, seed: u64) -> Vec<u64> {
    RsCode::<Q>::new(m, l).encode_table(&rand_table::<Q>(rows, m, seed), rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::Q;

    const FOREIGN_Q: u64 = 274877906837;

    fn check_systematic_and_parity<const Q: u64>(rows: usize, m: usize, l: usize, seed: u64) {
        let code = RsCode::<Q>::new(m, l);
        let data = rand_table::<Q>(rows, m, seed);
        let cw = code.encode_table(&data, rows);
        assert!(cw.iter().all(|&c| c < Q), "symbol outside F_q");
        for i in 0..rows {
            let sys = &cw[i * l..i * l + m];
            assert_eq!(sys, &data[i * m..i * m + m]);
            for x in m..l {
                let want = eval_interpolant::<Q>(sys, x as u64, &code.ctx.inv_fact);
                assert_eq!(cw[i * l + x], want, "row {i} point {x}");
            }
        }
    }

    fn dot<const Q: u64>(h: &[u64], weights: &[u64]) -> u64 {
        let mut acc = 0u64;
        for (&hi, &wi) in h.iter().zip(weights) {
            acc = (acc + mq::<Q>(hi, wi)) % Q;
        }
        acc
    }

    fn naive_h_r<const Q: u64>(ell: usize, m: usize, rho: u64) -> Vec<u64> {
        (0..ell)
            .map(|i| {
                let mut prod = 1u64;
                for j in 0..ell {
                    if j != i {
                        prod = mq::<Q>(prod, sq::<Q>(i as u64, j as u64));
                    }
                }
                let vi = inverse_mod(prod, Q);
                let (mut sum, mut term, base) = (0u64, 1u64, mq::<Q>(rho, i as u64));
                for _ in 0..(ell - m) {
                    sum = (sum + term) % Q;
                    term = mq::<Q>(term, base);
                }
                mq::<Q>(vi, sum)
            })
            .collect()
    }

    fn check_matches_naive<const Q: u64>(ell: usize, m: usize, rho: u64) {
        assert_eq!(WeightCtx::<Q>::new(ell, m).fold(rho), naive_h_r::<Q>(ell, m, rho));
    }

    fn check_batch_inverse<const Q: u64>(n: usize) {
        let orig: Vec<u64> = (0..n as u64).map(|x| (x * 1_000_003 + 7) % Q).collect();
        let mut a = orig.clone();
        batch_inverse::<Q>(&mut a);
        for i in 0..n {
            assert_eq!(mq::<Q>(a[i], orig[i]), 1, "i={i}");
        }
    }

    fn check_dual_code<const Q: u64>(ell: usize, m: usize, seed: u64) {
        let mut st = seed;
        let rho = splitmix(&mut st) % Q;
        let h = WeightCtx::<Q>::new(ell, m).fold(rho);
        let idx: Vec<u64> = (0..ell as u64).collect();
        for t in 0..m {
            assert_eq!(dot::<Q>(&h, &vec_pow::<Q>(&idx, t as u64)), 0, "t={t}");
        }
        assert_ne!(dot::<Q>(&h, &vec_pow::<Q>(&idx, m as u64)), 0);
    }

    fn check_crt_roundtrip<const Q: u64>() {
        let crt = Crt::<Q>::new(*PRIMES);
        let mut st = 42u64;
        for _ in 0..1000 {
            let x = (splitmix(&mut st) as u128) % ((PRIMES[0] as u128) * (PRIMES[1] as u128));
            let r = [
                (x % PRIMES[0] as u128) as u64,
                (x % PRIMES[1] as u128) as u64,
                (x % PRIMES[2] as u128) as u64,
            ];
            assert_eq!(crt.to_q(r[0], r[1], r[2]), (x % Q as u128) as u64);
        }
    }

    #[test]
    fn test_encode_matches_interpolant() {
        check_systematic_and_parity::<Q>(3, 128, 256, 0x1234);
    }

    #[test]
    fn test_codeword_is_rs() {
        check_systematic_and_parity::<Q>(1, 64, 128, 0xBEEF);
    }

    #[test]
    fn test_encode_over_a_foreign_field() {
        assert_eq!(RsCode::<FOREIGN_Q>::max_symbol(), FOREIGN_Q);
        check_systematic_and_parity::<FOREIGN_Q>(3, 64, 128, 0x5EED);
    }

    #[test]
    fn test_matches_naive() {
        check_matches_naive::<Q>(64, 32, 1234567);
    }

    #[test]
    fn test_batch_inverse_vectorised() {
        check_batch_inverse::<Q>(1 << 13);
    }

    #[test]
    fn test_dual_code() {
        check_dual_code::<Q>(256, 128, 0xD0E5);
    }

    #[test]
    fn test_dual_code_over_a_foreign_field() {
        check_dual_code::<FOREIGN_Q>(64, 32, 0x5EED);
    }

    #[test]
    fn test_crt_roundtrip() {
        check_crt_roundtrip::<Q>();
    }

    #[test]
    fn test_crt_roundtrip_over_a_foreign_field() {
        check_crt_roundtrip::<FOREIGN_Q>();
    }
}
