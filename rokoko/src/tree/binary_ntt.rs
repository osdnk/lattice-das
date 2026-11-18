use std::sync::LazyLock;

use rokoko::common::config::{DEGREE, MOD_Q as Q, SLOT_DEGREE};
use rokoko::common::ring_arithmetic::{Representation, RingElement};

const PART: usize = DEGREE / SLOT_DEGREE;
const RES: usize = PART / 8;
const SPREAD: u64 = {
    let mut m = 0;
    let mut t = 0;
    while t < 8 {
        m |= 1 << (RES * t);
        t += 1;
    }
    m
};

pub struct BinaryNtt {
    tables: Vec<u64>,
    twiddles: [[u64; 2]; 3],
}

pub static BINARY_NTT: LazyLock<Option<BinaryNtt>> = LazyLock::new(BinaryNtt::new);

fn mul(a: u64, b: u64) -> u64 {
    (a as u128 * b as u128 % Q as u128) as u64
}

fn pow(a: u64, e: usize) -> u64 {
    (0..e).fold(1, |x, _| mul(x, a))
}

fn reversed(x: usize, bits: u32) -> usize {
    x.reverse_bits() >> (usize::BITS - bits)
}

impl BinaryNtt {
    fn new() -> Option<BinaryNtt> {
        if !matches!(RES, 4 | 8) {
            return None;
        }
        let probe = |p: usize| {
            let mut y = RingElement::new(Representation::StridedCoefficients);
            y.v[p * PART + 1] = 1;
            y.to_representation(Representation::IncompleteNTT);
            y.v
        };
        let psi = probe(0)[0];
        let bits = PART.ilog2();
        let roots = (0..SLOT_DEGREE).all(|p| {
            let y = probe(p);
            (0..DEGREE).all(|k| y[k] == if k / PART == p { pow(psi, 2 * reversed(k % PART, bits) + 1) } else { 0 })
        });
        if !roots {
            return None;
        }
        let mut tables = vec![0; RES * 256 * 8];
        for b in 0..8 {
            let gamma = pow(psi, 2 * reversed(b, 3) + 1);
            let beta = pow(gamma, RES);
            let mut sums = [0; 256];
            for idx in 1..256 {
                sums[idx] = (sums[idx & (idx - 1)] + pow(beta, idx.trailing_zeros() as usize)) % Q;
            }
            for u in 0..RES {
                let scale = pow(gamma, u);
                for (idx, &sum) in sums.iter().enumerate() {
                    tables[(u * 256 + idx) * 8 + b] = mul(sum, scale);
                }
            }
        }
        let omega = pow(psi, 16);
        let twiddles = std::array::from_fn(|i| {
            let w = pow(omega, i + 1);
            [w, ((w as u128) << 52).div_euclid(Q as u128) as u64]
        });
        Some(BinaryNtt { tables, twiddles })
    }

    #[target_feature(enable = "avx512f,avx512bw,avx512ifma,bmi2")]
    pub fn plane_into(&self, c: &[u64; DEGREE], plane: usize, ntt: &mut RingElement, narrow: &mut [i16; DEGREE]) {
        use std::arch::x86_64::*;
        let (bit, one) = (_mm512_set1_epi64(1 << plane), _mm512_set1_epi16(1));
        let (q, zero, low) = (_mm512_set1_epi64(Q as i64), _mm512_setzero_si512(), _mm512_set1_epi64((1 << 52) - 1));
        let add = |a: __m512i, b: __m512i| {
            let s = _mm512_add_epi64(a, b);
            _mm512_min_epu64(s, _mm512_sub_epi64(s, q))
        };
        let sub = |a: __m512i, b: __m512i| {
            let d = _mm512_sub_epi64(a, b);
            _mm512_min_epu64(d, _mm512_add_epi64(d, q))
        };
        let times = |x: __m512i, [w, shoup]: [u64; 2]| {
            let hi = _mm512_madd52hi_epu64(zero, x, _mm512_set1_epi64(shoup as i64));
            let lo = _mm512_madd52lo_epu64(zero, x, _mm512_set1_epi64(w as i64));
            let r = _mm512_and_si512(_mm512_sub_epi64(lo, _mm512_madd52lo_epu64(zero, hi, q)), low);
            _mm512_min_epu64(r, _mm512_sub_epi64(r, q))
        };
        for p in 0..SLOT_DEGREE {
            let mut mask = 0u64;
            for g in 0..PART / 8 {
                let x = unsafe { _mm512_loadu_si512(c.as_ptr().add(p * PART + 8 * g) as *const __m512i) };
                mask |= (_mm512_test_epi64_mask(x, bit) as u64) << (8 * g);
            }
            for h in 0..PART / 32 {
                let lanes = _mm512_maskz_mov_epi16((mask >> (32 * h)) as u32, one);
                unsafe { _mm512_storeu_si512(narrow.as_mut_ptr().add(p * PART + 32 * h) as *mut __m512i, lanes) };
            }
            let mut a: [__m512i; RES] = std::array::from_fn(|u| {
                let idx = _pext_u64(mask, SPREAD << u) as usize;
                unsafe { _mm512_loadu_si512(self.tables.as_ptr().add((u * 256 + idx) * 8) as *const __m512i) }
            });
            let mut span = RES / 2;
            while span >= 1 {
                for start in (0..RES).step_by(2 * span) {
                    for i in 0..span {
                        let (x, y) = (a[start + i], a[start + i + span]);
                        a[start + i] = add(x, y);
                        let d = sub(x, y);
                        let e = i * (RES / 2 / span);
                        a[start + i + span] = if e == 0 { d } else { times(d, self.twiddles[e - 1]) };
                    }
                }
                span /= 2;
            }
            let out = unsafe { ntt.v.as_mut_ptr().add(p * PART) };
            let pick = |lo: [i64; 8]| unsafe { _mm512_loadu_si512(lo.as_ptr() as *const __m512i) };
            if RES == 8 {
                let s1: [__m512i; 8] = std::array::from_fn(|i| {
                    let (x, y) = (a[i & !1], a[i | 1]);
                    if i & 1 == 0 { _mm512_unpacklo_epi64(x, y) } else { _mm512_unpackhi_epi64(x, y) }
                });
                let (lo2, hi2) = (pick([0, 1, 8, 9, 4, 5, 12, 13]), pick([2, 3, 10, 11, 6, 7, 14, 15]));
                let s2: [__m512i; 8] = std::array::from_fn(|i| {
                    let base = (i & 4) + ((i & 3) >> 1);
                    let idx = if i & 1 == 0 { lo2 } else { hi2 };
                    _mm512_permutex2var_epi64(s1[base], idx, s1[base + 2])
                });
                let (lo4, hi4) = (pick([0, 1, 2, 3, 8, 9, 10, 11]), pick([4, 5, 6, 7, 12, 13, 14, 15]));
                for (b, (src, idx)) in [(0, lo4), (2, lo4), (1, lo4), (3, lo4), (0, hi4), (2, hi4), (1, hi4), (3, hi4)].into_iter().enumerate() {
                    let column = _mm512_permutex2var_epi64(s2[src], idx, s2[src + 4]);
                    unsafe { _mm512_storeu_si512(out.add(8 * b) as *mut __m512i, column) };
                }
            } else {
                let (x0, x1) = (_mm512_unpacklo_epi64(a[0], a[1]), _mm512_unpackhi_epi64(a[0], a[1]));
                let (x2, x3) = (_mm512_unpacklo_epi64(a[2], a[3]), _mm512_unpackhi_epi64(a[2], a[3]));
                let (lo, hi) = (pick([0, 1, 8, 9, 2, 3, 10, 11]), pick([4, 5, 12, 13, 6, 7, 14, 15]));
                let e = [
                    _mm512_permutex2var_epi64(x0, lo, x2),
                    _mm512_permutex2var_epi64(x1, lo, x3),
                    _mm512_permutex2var_epi64(x0, hi, x2),
                    _mm512_permutex2var_epi64(x1, hi, x3),
                ];
                let (lo4, hi4) = (pick([0, 1, 2, 3, 8, 9, 10, 11]), pick([4, 5, 6, 7, 12, 13, 14, 15]));
                for (v, (src, idx)) in [(0, lo4), (0, hi4), (2, lo4), (2, hi4)].into_iter().enumerate() {
                    let block = _mm512_permutex2var_epi64(e[src], idx, e[src + 1]);
                    unsafe { _mm512_storeu_si512(out.add(8 * v) as *mut __m512i, block) };
                }
            }
        }
        ntt.representation = Representation::IncompleteNTT;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sampler::splitmix;

    #[test]
    fn binary_planes_transform_as_the_ring_does() {
        rokoko::common::init_common();
        let ntt = BINARY_NTT.as_ref().expect("the ring NTT evaluates at the bit-reversed odd powers");
        let mut st = 0xB1A7;
        for trial in 0..200 {
            let mut c = [0u64; DEGREE];
            c.iter_mut().for_each(|x| *x = splitmix(&mut st) >> (trial % 64));
            for plane in [0, 1, trial % 64, 49, 63] {
                let (mut got, mut narrow) = (RingElement::new(Representation::IncompleteNTT), [0i16; DEGREE]);
                unsafe { ntt.plane_into(&c, plane, &mut got, &mut narrow) };
                let mut want = RingElement::new(Representation::StridedCoefficients);
                want.v.iter_mut().zip(&c).for_each(|(w, &x)| *w = x >> plane & 1);
                assert!(narrow.iter().zip(&want.v).all(|(&n, &w)| n as u64 == w), "trial {trial} plane {plane}");
                want.to_representation(Representation::IncompleteNTT);
                assert_eq!(got, want, "trial {trial} plane {plane}");
            }
        }
    }
}
