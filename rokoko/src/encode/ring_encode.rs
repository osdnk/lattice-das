use std::mem::MaybeUninit;

use rokoko::common::arithmetic::centered_i16_from_u64_mod_q;
use rokoko::common::config::{DEGREE, NUM_SLOTS, SLOT_DEGREE};
#[cfg(test)]
use rokoko::common::matrix::VerticallyAlignedMatrix;
use rokoko::common::ring_arithmetic::{Representation, RingElement};
use rokoko::protocol::project_coarse::Signed16RingElement;

use super::{num_threads, run_all};
use crate::config::Config;

const LIFT_TILE: usize = 32;

pub struct RingLift {
    q: u64,
    k: usize,
    base_log: u32,
    rows: usize,
    blocks: usize,
    l: usize,
    /// `Σ_d (b/2)·b^d`, b = 2^base_log: the digits of `v + shift` are carry-free fields.
    shift: u64,
    avx: bool,
}

impl RingLift {
    pub fn new(cfg: &Config) -> Self {
        let (q, k, base_log) = (cfg.q, cfg.k, cfg.base_log);
        let width = k as u32 * base_log;
        assert!(base_log >= 1 && width <= 63 && 1 << base_log < q, "k = {k}, base_log = {base_log}");
        assert!(cfg.rows.is_multiple_of(DEGREE), "rows = {} is not a multiple of {DEGREE}", cfg.rows);
        let shift = (0..k as u32).map(|d| (1u64 << (base_log - 1)) << (base_log * d)).sum::<u64>();
        assert!((q - 1) + shift < 1 << width, "balanced digits of q - 1 carry out of {width} bits");
        #[cfg(target_arch = "x86_64")]
        let avx = k == 8 && is_x86_feature_detected!("avx512f");
        #[cfg(not(target_arch = "x86_64"))]
        let avx = false;
        RingLift { q, k, base_log, rows: cfg.rows, blocks: cfg.blocks(), l: cfg.l(), shift, avx }
    }

    #[inline]
    fn digits_into(&self, dst: &mut [u64], values: &[u64], d: usize) {
        assert!(dst.len() == values.len() && values.len().is_multiple_of(8) && d < self.k);
        #[cfg(target_arch = "x86_64")]
        if self.avx {
            return unsafe { self.digits_into_avx512(dst, values, d) };
        }
        self.digits_into_scalar(dst, values, d)
    }

    fn digits_into_scalar(&self, dst: &mut [u64], values: &[u64], d: usize) {
        let (low, half, at) = ((1u64 << self.base_log) - 1, 1i64 << (self.base_log - 1), self.base_log * d as u32);
        for (s, &v) in dst.iter_mut().zip(values) {
            let signed = (((v + self.shift) >> at) & low) as i64 - half;
            *s = if signed < 0 { (self.q as i64 + signed) as u64 } else { signed as u64 };
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx512f")]
    unsafe fn digits_into_avx512(&self, dst: &mut [u64], values: &[u64], d: usize) {
        use std::arch::x86_64::*;
        let b = self.base_log as i64;
        let at = _mm_cvtsi64_si128(b * d as i64);
        let shift = _mm512_set1_epi64(self.shift as i64);
        let low = _mm512_set1_epi64((1i64 << b) - 1);
        let bias = _mm512_set1_epi64(1i64 << (b - 1));
        let vq = _mm512_set1_epi64(self.q as i64);
        let zero = _mm512_setzero_si512();
        for (out, v) in dst.chunks_exact_mut(8).zip(values.chunks_exact(8)) {
            let t = _mm512_add_epi64(_mm512_loadu_si512(v.as_ptr() as *const __m512i), shift);
            let signed = _mm512_sub_epi64(_mm512_and_si512(_mm512_srl_epi64(t, at), low), bias);
            let neg = _mm512_cmpgt_epi64_mask(zero, signed);
            let res = _mm512_mask_add_epi64(signed, neg, signed, vq);
            _mm512_storeu_si512(out.as_mut_ptr() as *mut __m512i, res);
        }
    }

    /// `dst` starts at `-shift`.
    #[inline]
    fn add_digits(&self, dst: &mut [u64], digits: &[u64], d: usize) {
        assert!(dst.len() == digits.len() && digits.len().is_multiple_of(8) && d < self.k);
        #[cfg(target_arch = "x86_64")]
        if self.avx {
            return unsafe { self.add_digits_avx512(dst, digits, d) };
        }
        self.add_digits_scalar(dst, digits, d)
    }

    fn add_digits_scalar(&self, dst: &mut [u64], digits: &[u64], d: usize) {
        let (q, half, at) = (self.q, 1i64 << (self.base_log - 1), self.base_log * d as u32);
        for (v, &c) in dst.iter_mut().zip(digits) {
            let signed = if c > q / 2 { c as i64 - q as i64 } else { c as i64 };
            *v = v.wrapping_add(((signed + half) as u64) << at);
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx512f")]
    unsafe fn add_digits_avx512(&self, dst: &mut [u64], digits: &[u64], d: usize) {
        use std::arch::x86_64::*;
        let b = self.base_log as i64;
        let at = _mm_cvtsi64_si128(b * d as i64);
        let bias = _mm512_set1_epi64(1i64 << (b - 1));
        let vq = _mm512_set1_epi64(self.q as i64);
        let half = _mm512_set1_epi64((self.q / 2) as i64);
        for (v, c) in dst.chunks_exact_mut(8).zip(digits.chunks_exact(8)) {
            let c = _mm512_loadu_si512(c.as_ptr() as *const __m512i);
            let neg = _mm512_cmpgt_epi64_mask(c, half);
            let raw = _mm512_add_epi64(_mm512_mask_sub_epi64(c, neg, c, vq), bias);
            let acc = _mm512_loadu_si512(v.as_ptr() as *const __m512i);
            _mm512_storeu_si512(v.as_mut_ptr() as *mut __m512i, _mm512_add_epi64(acc, _mm512_sll_epi64(raw, at)));
        }
    }

    /// `(blocks, l)`: the leaves are `l` columns of `blocks` ring elements.
    pub fn shape(&self) -> (usize, usize) {
        (self.blocks, self.l)
    }

    /// Column-major: slot `j·blocks + d·(rows/DEGREE) + b` has coefficient `r` = digit `d` of
    /// `C[b·DEGREE + r, j]`, so column `j` owns `out[j·blocks .. (j+1)·blocks]`; `out_i16` gets every slot's `narrow` form.
    pub fn lift_into(
        &self,
        cw: &[u64],
        out: &mut [MaybeUninit<RingElement>],
        out_i16: &mut [MaybeUninit<Signed16RingElement>],
    ) {
        let (blocks, l, rows) = (self.blocks, self.l, self.rows);
        let (n, per) = (blocks * l, rows / DEGREE);
        assert_eq!(cw.len(), rows * l, "codeword table shape");
        assert_eq!((out.len(), out_i16.len()), (n, n), "the leaves are {blocks} x {l}");
        let cols = l.div_ceil(LIFT_TILE).div_ceil(num_threads()) * LIFT_TILE;
        let bands = out.chunks_mut(cols * blocks).zip(out_i16.chunks_mut(cols * blocks));
        run_all(bands.enumerate().map(|(ci, (out, out_i16))| {
            move || {
                let mut tile = vec![0u64; rows * LIFT_TILE.min(l)];
                let tiles = out.chunks_mut(LIFT_TILE * blocks).zip(out_i16.chunks_mut(LIFT_TILE * blocks));
                for (ti, (out, out_i16)) in tiles.enumerate() {
                    let (j0, width) = (ci * cols + ti * LIFT_TILE, out.len() / blocks);
                    for (i, row) in cw.chunks_exact(l).enumerate() {
                        for (dj, &v) in row[j0..j0 + width].iter().enumerate() {
                            tile[dj * rows + i] = v;
                        }
                    }
                    let columns = out.chunks_exact_mut(blocks).zip(out_i16.chunks_exact_mut(blocks)).zip(tile.chunks_exact(rows));
                    for ((out, out_i16), column) in columns {
                        let digits = out.chunks_exact_mut(per).zip(out_i16.chunks_exact_mut(per));
                        for (d, (out, out_i16)) in digits.enumerate() {
                            for ((slot, slot_i16), src) in out.iter_mut().zip(out_i16).zip(column.chunks_exact(DEGREE)) {
                                let x = slot.write(RingElement::new(Representation::Coefficients));
                                self.digits_into(&mut x.v, src, d);
                                x.to_representation(Representation::StridedCoefficients);
                                slot_i16.write(narrow(x));
                                x.to_representation(Representation::IncompleteNTT);
                            }
                        }
                    }
                }
            }
        }));
    }

    /// `lift_into` on its own: `w[(b, j)]` is slot `j·blocks + b`.
    #[cfg(test)]
    pub fn lift_to_witness(&self, cw: &[u64]) -> VerticallyAlignedMatrix<RingElement> {
        let (blocks, l) = self.shape();
        let n = blocks * l;
        let (mut data, mut data_i16) = (Vec::with_capacity(n), Vec::<Signed16RingElement>::with_capacity(n));
        self.lift_into(cw, &mut data.spare_capacity_mut()[..n], &mut data_i16.spare_capacity_mut()[..n]);
        // SAFETY: `lift_into` writes every slot of `[..n]`.
        unsafe { data.set_len(n) };
        VerticallyAlignedMatrix { data, width: l, height: blocks, used_cols: l }
    }
}

pub const ZERO_I16: Signed16RingElement = Signed16RingElement([0; DEGREE]);

/// `x`'s strided coefficients centered into i16: what `prepare_i16_witness` makes of its NTT.
pub fn narrow(x: &RingElement) -> Signed16RingElement {
    assert_eq!(x.representation, Representation::StridedCoefficients);
    let mut out = ZERO_I16;
    centered_i16_from_u64_mod_q(&mut out.0, &x.v);
    out
}

// Read by the openings, still to be ported.
#[allow(dead_code)]
impl RingLift {
    /// One column of `lift_into`, rebuilt by the verifier from opened values.
    pub fn column_digits(&self, values: &[u64]) -> Vec<RingElement> {
        assert!(values.len().is_multiple_of(DEGREE), "column is not a whole number of blocks");
        let mut out = Vec::with_capacity(self.k * values.len() / DEGREE);
        for d in 0..self.k {
            for src in values.chunks_exact(DEGREE) {
                let mut x = RingElement::zero(Representation::Coefficients);
                self.digits_into(&mut x.v, src, d);
                x.to_representation(Representation::IncompleteNTT);
                out.push(x);
            }
        }
        out
    }

    pub fn column_values_i16(&self, column: &[Signed16RingElement]) -> Vec<u64> {
        assert!(column.len().is_multiple_of(self.k), "column is not a whole number of digit-columns");
        let per = column.len() / self.k;
        let mut out = vec![0u64; per * DEGREE];
        for (b, dst) in out.chunks_exact_mut(DEGREE).enumerate() {
            #[cfg(target_arch = "x86_64")]
            if self.avx && matches!(SLOT_DEGREE, 2 | 4) {
                unsafe { self.signed_values_into_avx512(dst, column, per, b) };
                continue;
            }
            self.signed_values_into_scalar(dst, column, per, b);
        }
        out
    }

    fn signed_values_into_scalar(&self, dst: &mut [u64], column: &[Signed16RingElement], per: usize, b: usize) {
        let (half, log) = (1i64 << (self.base_log - 1), SLOT_DEGREE.ilog2());
        dst.fill(self.shift.wrapping_neg());
        for (d, x) in column[b..].iter().step_by(per).enumerate() {
            for (r, v) in dst.iter_mut().enumerate() {
                let c = x.0[(r & (SLOT_DEGREE - 1)) * NUM_SLOTS + (r >> log)] as i64;
                *v = v.wrapping_add(((c + half) as u64) << (self.base_log * d as u32));
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx512f")]
    unsafe fn signed_values_into_avx512(&self, dst: &mut [u64], column: &[Signed16RingElement], per: usize, b: usize) {
        use std::arch::x86_64::*;
        let base = self.base_log as i64;
        let half = _mm512_set1_epi64(1 << (base - 1));
        let xs: [*const i16; 8] = std::array::from_fn(|d| column[d * per + b].0.as_ptr());
        let ats: [__m128i; 8] = std::array::from_fn(|d| _mm_cvtsi64_si128(base * d as i64));
        for (i, out) in dst.chunks_exact_mut(8).enumerate() {
            let mut acc = _mm512_set1_epi64(self.shift.wrapping_neg() as i64);
            for (&x, &at) in xs.iter().zip(&ats) {
                let lanes = match SLOT_DEGREE {
                    2 => unsafe {
                        let lo = _mm_loadl_epi64(x.add(4 * i) as *const __m128i);
                        _mm_unpacklo_epi16(lo, _mm_loadl_epi64(x.add(NUM_SLOTS + 4 * i) as *const __m128i))
                    },
                    _ => {
                        let pair = |p: usize| unsafe { _mm_cvtsi32_si128((x.add(p * NUM_SLOTS + 2 * i) as *const i32).read_unaligned()) };
                        _mm_unpacklo_epi32(_mm_unpacklo_epi16(pair(0), pair(1)), _mm_unpacklo_epi16(pair(2), pair(3)))
                    }
                };
                let digit = _mm512_add_epi64(_mm512_cvtepi16_epi64(lanes), half);
                acc = _mm512_add_epi64(acc, _mm512_sll_epi64(digit, at));
            }
            unsafe { _mm512_storeu_si512(out.as_mut_ptr() as *mut __m512i, acc) };
        }
    }

    pub fn column_values(&self, column: &[RingElement]) -> Vec<u64> {
        assert!(column.len().is_multiple_of(self.k), "column is not a whole number of digit-columns");
        let per = column.len() / self.k;
        let mut out = vec![self.shift.wrapping_neg(); per * DEGREE];
        for (d, digits) in column.chunks_exact(per).enumerate() {
            for (x, dst) in digits.iter().zip(out.chunks_exact_mut(DEGREE)) {
                let mut c = x.clone();
                c.to_representation(Representation::Coefficients);
                self.add_digits(dst, &c.v, d);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::rs_encode::RsCode;
    use crate::sampler::sample_data;

    fn small() -> Config {
        Config { m_log: 7, rows: 256, ..Config::default() }
    }

    fn wide_digits() -> Config {
        Config { k: 4, base_log: 14, ..small() }
    }

    fn check_values_invert_digits(cfg: &Config) {
        let (q, k) = (cfg.q, cfg.k);
        let lift = RingLift::new(cfg);
        let mut values = vec![0, 1, q - 1, q / 2, q / 2 + 1, (1 << cfg.base_log) - 1];
        values.extend(sample_data(cfg, 0xD161));
        values.truncate(values.len() & !7);
        let n = values.len();
        let (mut back, mut back_scalar) = (vec![lift.shift.wrapping_neg(); n], vec![lift.shift.wrapping_neg(); n]);
        for d in 0..k {
            let (mut digits, mut scalar) = (vec![0u64; n], vec![0u64; n]);
            lift.digits_into(&mut digits, &values, d);
            lift.digits_into_scalar(&mut scalar, &values, d);
            assert_eq!(digits, scalar);
            lift.add_digits(&mut back, &digits, d);
            lift.add_digits_scalar(&mut back_scalar, &digits, d);
        }
        assert_eq!(back, values);
        assert_eq!(back_scalar, values);
    }

    fn check_lift_recomposes(cfg: &Config, seed: u64) {
        let (q, k, bl, l, per) = (cfg.q, cfg.k, cfg.base_log, cfg.l(), cfg.rows / DEGREE);
        let cw = RsCode::new(cfg).encode_table(&sample_data(cfg, seed), cfg.rows);
        let lift = RingLift::new(cfg);
        let w = lift.lift_to_witness(&cw);
        assert_eq!((w.height, w.width), (cfg.blocks(), l));
        let half = 1i128 << (bl - 1);
        for j in 0..l {
            let col: Vec<u64> = (0..cfg.rows).map(|i| cw[i * l + j]).collect();
            assert_eq!(lift.column_digits(&col), w.data[j * w.height..(j + 1) * w.height]);
            let coeffs: Vec<RingElement> = (0..w.height)
                .map(|i| {
                    assert_eq!(w[(i, j)].representation, Representation::IncompleteNTT);
                    let mut x = w[(i, j)].clone();
                    x.to_representation(Representation::Coefficients);
                    x
                })
                .collect();
            for b in 0..per {
                for r in 0..DEGREE {
                    let acc: i128 = (0..k)
                        .map(|d| {
                            let c = coeffs[d * per + b].v[r];
                            let signed = if c > q / 2 { c as i128 - q as i128 } else { c as i128 };
                            assert!((-half..half).contains(&signed), "digit {signed} at ({j}, {d}, {b}, {r})");
                            signed << (bl as usize * d)
                        })
                        .sum();
                    assert_eq!(acc.rem_euclid(q as i128) as u64, cw[(b * DEGREE + r) * l + j]);
                }
            }
        }
    }

    #[test]
    fn test_values_into_inverts_digits_into() {
        check_values_invert_digits(&small());
    }

    #[test]
    fn test_values_into_inverts_digits_into_scalar_k4() {
        check_values_invert_digits(&wide_digits());
    }

    #[test]
    fn test_lift_recomposes() {
        check_lift_recomposes(&small(), 0xC0DE);
    }

    #[test]
    fn test_lift_recomposes_scalar_k4() {
        check_lift_recomposes(&wide_digits(), 0xC0DF);
    }

    #[test]
    fn test_lift_recomposes_across_tiles() {
        check_lift_recomposes(&Config { m_log: 3, ..small() }, 0xC0E0);
        check_lift_recomposes(&Config { m_log: 9, ..small() }, 0xC0E1);
    }

    #[test]
    fn test_column_values_i16_are_the_column_values() {
        for cfg in [small(), wide_digits()] {
            let lift = RingLift::new(&cfg);
            let cw = RsCode::new(&cfg).encode_table(&sample_data(&cfg, 0xC02), cfg.rows);
            let n = cfg.blocks() * cfg.l();
            let (mut data, mut data_i16) = (Vec::with_capacity(n), Vec::<Signed16RingElement>::with_capacity(n));
            lift.lift_into(&cw, &mut data.spare_capacity_mut()[..n], &mut data_i16.spare_capacity_mut()[..n]);
            unsafe { (data.set_len(n), data_i16.set_len(n)) };
            assert_eq!(lift.avx, cfg.k == 8 && is_x86_feature_detected!("avx512f"));
            for (x, x16) in data.chunks(cfg.blocks()).zip(data_i16.chunks(cfg.blocks())) {
                let want = lift.column_values(x);
                assert_eq!(lift.column_values_i16(x16), want);
                let mut scalar = vec![0; want.len()];
                for (b, dst) in scalar.chunks_mut(DEGREE).enumerate() {
                    lift.signed_values_into_scalar(dst, x16, cfg.rows / DEGREE, b);
                }
                assert_eq!(scalar, want);
            }
        }
    }

    #[test]
    fn test_column_values_inverts_column_digits() {
        let cfg = small();
        let lift = RingLift::new(&cfg);
        let col = sample_data(&cfg, 0xC01)[..cfg.rows].to_vec();
        assert_eq!(lift.column_values(&lift.column_digits(&col)), col);
    }
}
