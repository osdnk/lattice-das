//! Binary digit planes of `v + offset`; a balanced-small digest needs only `used` of them.

use std::mem::MaybeUninit;

use rokoko::common::config::{DEGREE, MOD_Q as Q};
use rokoko::common::decomposition::compose_from_decomposed;
use rokoko::common::ring_arithmetic::{Representation, RingElement};
use rokoko::hexl::bindings::{eltwise_add_mod, eltwise_sub_mod};
use rokoko::protocol::project_coarse::Signed16RingElement;

use crate::config::DigitFormat;
use crate::encode::ring_encode::{narrow, ZERO_I16};

/// `fmt.stride` planes of `v`, of which only `fmt.used` are ever nonzero.
pub fn split(v: &RingElement, fmt: DigitFormat) -> Vec<RingElement> {
    let mut planes = Vec::with_capacity(fmt.stride);
    split_into(v, fmt, &mut planes.spare_capacity_mut()[..fmt.stride], None);
    // SAFETY: `split_into` writes every one of the `stride` slots.
    unsafe { planes.set_len(fmt.stride) };
    planes
}

/// `split` into `planes`, and each plane's `narrow` form into `planes_i16` when given.
pub fn split_into(
    v: &RingElement,
    fmt: DigitFormat,
    planes: &mut [MaybeUninit<RingElement>],
    planes_i16: Option<&mut [MaybeUninit<Signed16RingElement>]>,
) {
    assert_eq!(planes.len(), fmt.stride);
    assert!(planes_i16.as_ref().is_none_or(|p| p.len() == fmt.stride));
    let mut c = v.clone();
    c.to_representation(Representation::StridedCoefficients);
    if fmt.offset != 0 {
        recenter(&mut c.v, fmt.offset);
    }
    let used = fmt.used;
    assert!(fits(&c.v, used), "digest overflows {used} planes; its prime is too large for them");
    let (live, zero) = planes.split_at_mut(used);
    let (mut live_i16, zero_i16) = planes_i16.map(|p| p.split_at_mut(used)).unzip();
    for (i, d) in live.iter_mut().enumerate() {
        let d = d.write(RingElement::new(Representation::StridedCoefficients));
        extract_bit(&mut d.v, &c.v, i);
        if let Some(out) = &mut live_i16 {
            out[i].write(narrow(d));
        }
        d.to_representation(Representation::IncompleteNTT);
    }
    for d in zero {
        d.write(RingElement::new(Representation::IncompleteNTT));
    }
    for d in zero_i16.into_iter().flatten() {
        d.write(ZERO_I16);
    }
}

pub fn split_streamed(
    v: &RingElement,
    fmt: DigitFormat,
    live: &mut [RingElement],
    planes: &mut [MaybeUninit<RingElement>],
    planes_i16: &mut [MaybeUninit<Signed16RingElement>],
) {
    let used = fmt.used;
    assert_eq!((live.len(), planes.len(), planes_i16.len()), (used, used, used));
    let mut c = [0; DEGREE];
    v.strided_coefficients_into(&mut c);
    if fmt.offset != 0 {
        recenter(&mut c, fmt.offset);
    }
    assert!(fits(&c, used), "digest overflows {used} planes; its prime is too large for them");
    #[cfg(all(target_arch = "x86_64", target_feature = "avx512ifma", target_feature = "avx512bw", target_feature = "bmi2"))]
    if let Some(ntt) = super::binary_ntt::BINARY_NTT.as_ref() {
        let mut narrow = ZERO_I16;
        for (i, ((d, out), out_i16)) in live.iter_mut().zip(planes).zip(planes_i16).enumerate() {
            unsafe { ntt.plane_into(&c, i, d, &mut narrow.0) };
            stream_i16(out_i16, &narrow);
            stream(out, d);
        }
        return;
    }
    for (i, ((d, out), out_i16)) in live.iter_mut().zip(planes).zip(planes_i16).enumerate() {
        d.representation = Representation::StridedCoefficients;
        extract_bit(&mut d.v, &c, i);
        stream_i16(out_i16, &narrow(d));
        d.to_representation(Representation::IncompleteNTT);
        stream(out, d);
    }
}

const _: () = assert!(
    std::mem::size_of::<RingElement>() == 8 * DEGREE + 64
        && std::mem::align_of::<RingElement>() == 64
        && std::mem::offset_of!(RingElement, v) == 0
        && std::mem::offset_of!(RingElement, representation) == 8 * DEGREE
        && std::mem::size_of::<Representation>() == 1
);

#[cfg(all(target_arch = "x86_64", target_feature = "avx512f"))]
unsafe fn stream_tail(dst: &mut MaybeUninit<RingElement>, representation: Representation) {
    use std::arch::x86_64::*;
    let byte = unsafe { *(&representation as *const Representation as *const u8) };
    let tail = unsafe { (dst.as_mut_ptr() as *mut u64).add(DEGREE) as *mut __m512i };
    unsafe { _mm512_stream_si512(tail, _mm512_maskz_set1_epi64(1, byte as i64)) };
}

pub fn zeroed_slot(x: &mut MaybeUninit<RingElement>) {
    #[cfg(all(target_arch = "x86_64", target_feature = "avx512f"))]
    unsafe {
        stream_tail(x, Representation::IncompleteNTT)
    };
    #[cfg(not(all(target_arch = "x86_64", target_feature = "avx512f")))]
    unsafe {
        (&raw mut (*x.as_mut_ptr()).representation).write(Representation::IncompleteNTT)
    };
}

pub fn stream(dst: &mut MaybeUninit<RingElement>, src: &RingElement) {
    #[cfg(all(target_arch = "x86_64", target_feature = "avx512f"))]
    unsafe {
        use std::arch::x86_64::*;
        let to = dst.as_mut_ptr() as *mut __m512i;
        for b in 0..DEGREE / 8 {
            _mm512_stream_si512(to.add(b), _mm512_load_si512(src.v.as_ptr().add(8 * b) as *const __m512i));
        }
        stream_tail(dst, src.representation);
    }
    #[cfg(not(all(target_arch = "x86_64", target_feature = "avx512f")))]
    dst.write(src.clone());
}

pub fn stream_i16(dst: &mut MaybeUninit<Signed16RingElement>, src: &Signed16RingElement) {
    #[cfg(all(target_arch = "x86_64", target_feature = "avx512f"))]
    if dst.as_ptr() as usize & 63 == 0 {
        unsafe {
            use std::arch::x86_64::*;
            let to = dst.as_mut_ptr() as *mut __m512i;
            for b in 0..DEGREE / 32 {
                _mm512_stream_si512(to.add(b), _mm512_loadu_si512(src.0.as_ptr().add(32 * b) as *const __m512i));
            }
        }
        return;
    }
    dst.write(*src);
}

pub fn fence() {
    #[cfg(all(target_arch = "x86_64", target_feature = "avx512f"))]
    unsafe {
        std::arch::x86_64::_mm_sfence()
    };
}

pub fn join(planes: &[RingElement], fmt: DigitFormat) -> Vec<RingElement> {
    let mut out = compose_from_decomposed(planes, 1, fmt.stride);
    if fmt.offset != 0 {
        let back = offset_element(fmt.offset);
        out.iter_mut().for_each(|v| *v -= &back);
    }
    out
}

pub fn offset_element(offset: u64) -> RingElement {
    let mut x = RingElement::all(offset, Representation::Coefficients);
    x.to_representation(Representation::IncompleteNTT);
    x
}

pub fn digest_is_shippable(x: &RingElement, fmt: DigitFormat) -> bool {
    let mut c = x.clone();
    c.to_representation(Representation::StridedCoefficients);
    recenter(&mut c.v, fmt.offset);
    fits(&c.v, fmt.used)
}

/// The shipped form: NTT residues when full-range, recentered coefficients when small.
pub fn pack(x: &RingElement, fmt: DigitFormat) -> [u64; DEGREE] {
    if fmt.offset == 0 {
        return x.v;
    }
    let mut c = x.clone();
    c.to_representation(Representation::Coefficients);
    recenter(&mut c.v, fmt.offset);
    assert!(fits(&c.v, fmt.used), "digest does not fit {} planes", fmt.used);
    c.v
}

pub fn unpack(words: &[u64; DEGREE], fmt: DigitFormat) -> Option<RingElement> {
    if fmt.offset == 0 {
        let full = words.iter().all(|&c| c < Q);
        return full.then_some(RingElement { v: *words, representation: Representation::IncompleteNTT });
    }
    if !fits(words, fmt.used) {
        return None;
    }
    let mut x = RingElement { v: sub_scalar(words, fmt.offset), representation: Representation::Coefficients };
    x.to_representation(Representation::IncompleteNTT);
    Some(x)
}

/// `v - c mod q`, for `v` and `c` below `q`.
pub fn sub_scalar(v: &[u64; DEGREE], c: u64) -> [u64; DEGREE] {
    let mut out = [0; DEGREE];
    // SAFETY: three distinct buffers of `DEGREE` words.
    unsafe { eltwise_sub_mod(out.as_mut_ptr(), v.as_ptr(), [c; DEGREE].as_ptr(), DEGREE as u64, Q) };
    out
}

/// `v + c mod q`, for `v` and `c` below `q`.
pub fn add_scalar(v: &[u64; DEGREE], c: u64) -> [u64; DEGREE] {
    let mut out = [0; DEGREE];
    // SAFETY: three distinct buffers of `DEGREE` words.
    unsafe { eltwise_add_mod(out.as_mut_ptr(), v.as_ptr(), [c; DEGREE].as_ptr(), DEGREE as u64, Q) };
    out
}

/// A full residue costs its width; a small word its magnitude plus a sign bit.
pub fn word_bits(w: u64, fmt: DigitFormat) -> usize {
    if fmt.offset == 0 {
        return Q.ilog2() as usize + 1;
    }
    match (w as i64 - fmt.offset as i64).unsigned_abs() {
        0 => 0,
        c => c.ilog2() as usize + 2,
    }
}

fn fits(v: &[u64; DEGREE], used: usize) -> bool {
    v.iter().all(|&c| c < 1 << used)
}

/// `c mod q` centered to `(-q/2, q/2]` and biased by `offset`, in place.
#[inline]
pub fn recenter(v: &mut [u64; DEGREE], offset: u64) {
    #[cfg(all(target_arch = "x86_64", target_feature = "avx512f"))]
    unsafe {
        use std::arch::x86_64::*;
        let vq = _mm512_set1_epi64(Q as i64);
        let half = _mm512_set1_epi64((Q / 2) as i64);
        let bias = _mm512_set1_epi64(offset as i64);
        for b in (0..DEGREE).step_by(8) {
            let c = _mm512_loadu_si512(v.as_ptr().add(b) as *const __m512i);
            let neg = _mm512_cmpgt_epi64_mask(c, half);
            let signed = _mm512_mask_sub_epi64(c, neg, c, vq);
            _mm512_storeu_si512(v.as_mut_ptr().add(b) as *mut __m512i, _mm512_add_epi64(signed, bias));
        }
    }
    #[cfg(not(all(target_arch = "x86_64", target_feature = "avx512f")))]
    for c in v.iter_mut() {
        let signed = if *c > Q / 2 { c.wrapping_sub(Q) } else { *c };
        *c = signed.wrapping_add(offset);
    }
}

#[inline]
pub fn extract_bit(dst: &mut [u64; DEGREE], src: &[u64; DEGREE], i: usize) {
    #[cfg(all(target_arch = "x86_64", target_feature = "avx512f"))]
    unsafe {
        use std::arch::x86_64::*;
        let count = _mm_cvtsi32_si128(i as i32);
        let one = _mm512_set1_epi64(1);
        for b in (0..DEGREE).step_by(8) {
            let x = _mm512_srl_epi64(_mm512_loadu_si512(src.as_ptr().add(b) as *const __m512i), count);
            _mm512_storeu_si512(dst.as_mut_ptr().add(b) as *mut __m512i, _mm512_and_si512(x, one));
        }
    }
    #[cfg(not(all(target_arch = "x86_64", target_feature = "avx512f")))]
    for c in 0..DEGREE {
        dst[c] = (src[c] >> i) & 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use rokoko::common::decomposition::decompose_bits;

    /// Coefficients walking `[-offset, offset)`, so both ends and the sign boundary are hit.
    fn spread(fmt: DigitFormat) -> RingElement {
        let half = fmt.offset as i64;
        let mut x = RingElement::all(0, Representation::Coefficients);
        for (i, c) in x.v.iter_mut().enumerate() {
            let signed = -half + (i as i64 * (2 * half - 1)) / (DEGREE as i64 - 1);
            *c = if signed < 0 { (Q as i64 + signed) as u64 } else { signed as u64 };
        }
        x.to_representation(Representation::IncompleteNTT);
        x
    }

    fn assert_planes(planes: &[RingElement], fmt: DigitFormat) {
        assert_eq!(planes.len(), fmt.stride);
        for (i, p) in planes.iter().enumerate() {
            let mut c = p.clone();
            c.to_representation(Representation::Coefficients);
            assert!(c.v.iter().all(|&b| b < 2), "plane {i} is not binary");
            assert!(i < fmt.used || c.v.iter().all(|&b| b == 0), "padding plane {i} is not zero");
        }
    }

    #[test]
    fn offset_split_join_round_trips() {
        rokoko::common::init_common();
        let fmt = Config::default().a2_digits();
        let v = spread(fmt);
        let planes = split(&v, fmt);
        assert_planes(&planes, fmt);
        assert_eq!(join(&planes, fmt), vec![v.clone()]);
        assert!(digest_is_shippable(&v, fmt));
    }

    #[test]
    fn full_range_split_join_round_trips_and_matches_rokoko() {
        rokoko::common::init_common();
        let fmt = Config::default().a0_digits();
        for _ in 0..4 {
            let v = RingElement::random(Representation::IncompleteNTT);
            let planes = split(&v, fmt);
            assert_planes(&planes, fmt);
            assert_eq!(planes, decompose_bits(std::slice::from_ref(&v), fmt.stride));
            assert_eq!(join(&planes, fmt), vec![v]);
        }
    }

    #[test]
    fn pack_unpack_round_trips() {
        rokoko::common::init_common();
        let cfg = Config::default();
        let (node, a0) = (cfg.a2_digits(), cfg.a0_digits());
        let v = spread(node);
        assert_eq!(unpack(&pack(&v, node), node), Some(v));
        let r = RingElement::random(Representation::IncompleteNTT);
        assert_eq!(unpack(&pack(&r, a0), a0), Some(r));
        assert_eq!(unpack(&[1 << node.used; DEGREE], node), None);
        assert_eq!(unpack(&[Q; DEGREE], a0), None);
    }

    #[test]
    #[should_panic(expected = "digest overflows")]
    fn out_of_range_digest_is_refused() {
        rokoko::common::init_common();
        let fmt = Config::default().a2_digits();
        let mut v = spread(fmt);
        v += &offset_element(1);
        assert!(!digest_is_shippable(&v, fmt));
        split(&v, fmt);
    }
}
