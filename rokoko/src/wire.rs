//! Byte coding of the package's own fields, after rokoko's `protocol::wire` (6298afe), whose coder
//! is private: a residue, centred mod q, is split into its octave `b = bitlen(|c|)`, coded with an
//! 8-lane interleaved rANS against a histogram measured on the message itself, one per `Role`,
//! quantised into the header, and a raw `b`-bit field holding the mantissa and the sign. A role
//! whose histogram saves under 2% ships raw `bitlen(q - 1)`-bit residues instead. Uniform residues
//! pay about `ceil(log2 q)`, small ones their own scale, zero nothing; shapes travel as varints.
//! A message is: version, the u32 lengths of header, shape and rANS stream, then those and the raw bits.

use rokoko::common::config::{DEGREE, MOD_Q as Q};
use rokoko::common::ring_arithmetic::{Representation, RingElement};
pub use rokoko::protocol::wire::WireError;

use crate::config::DigitFormat;
use crate::tree::digits::{add_scalar, sub_scalar};
use crate::tree::opening::Digest;

const SCALE_BITS: u32 = 12;
const SCALE: u32 = 1 << SCALE_BITS;
const RANS_LOW: u32 = 1 << 16;
const LANES: usize = 8;
const SYMBOLS: usize = 56;
const ROLES: usize = 6;
const MAX_RING: usize = 1 << 12;
const VERSION: u8 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Role {
    Leaf,
    Fat,
    Slim,
    Commitment,
    Norm,
    Binariness,
}

pub type Wire<T> = Result<T, WireError>;

pub fn ensure(ok: bool) -> Wire<()> {
    if ok { Ok(()) } else { Err(WireError::Malformed) }
}

fn residue_bits() -> u32 {
    u64::BITS - (Q - 1).leading_zeros()
}

fn centred(v: u64) -> i64 {
    if v > Q / 2 { -((Q - v) as i64) } else { v as i64 }
}

fn octave(c: i64) -> usize {
    (u64::BITS - c.unsigned_abs().leading_zeros()) as usize
}

/// `parts`, each behind its u32 length.
pub fn frame<const N: usize>(parts: [&[u8]; N]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 * N + parts.iter().map(|p| p.len()).sum::<usize>());
    for p in parts {
        out.extend_from_slice(&(p.len() as u32).to_le_bytes());
    }
    parts.iter().for_each(|p| out.extend_from_slice(p));
    out
}

/// Inverse of `frame`; the lengths must account for every byte.
pub fn sections<const N: usize>(bytes: &[u8]) -> Wire<[&[u8]; N]> {
    let (lens, mut rest) = bytes.split_at_checked(4 * N).ok_or(WireError::Truncated)?;
    let lens = lens.chunks_exact(4).map(|l| u32::from_le_bytes(l.try_into().unwrap()) as usize);
    let total: usize = lens.clone().sum();
    if total != rest.len() {
        return Err(if total > rest.len() { WireError::Truncated } else { WireError::Malformed });
    }
    let mut out = [&[][..]; N];
    for (slot, len) in out.iter_mut().zip(lens) {
        (*slot, rest) = rest.split_at(len);
    }
    Ok(out)
}

#[derive(Default)]
struct BitWriter {
    words: Vec<u64>,
    acc: u64,
    n: u32,
}

impl BitWriter {
    #[inline]
    fn put(&mut self, value: u64, bits: u32) {
        debug_assert!(bits <= 64);
        if bits == 0 {
            return;
        }
        let value = value & (u64::MAX >> (64 - bits));
        self.acc |= value << self.n;
        let total = self.n + bits;
        if total < 64 {
            self.n = total;
            return;
        }
        self.words.push(self.acc);
        self.acc = if self.n == 0 { 0 } else { value >> (64 - self.n) };
        self.n = total - 64;
    }

    fn put_wide(&mut self, value: u64, bits: u32) {
        self.put(value, bits);
    }

    fn put_gamma(&mut self, value: u64) {
        let k = value.ilog2();
        self.put(0, k);
        self.put(1, 1);
        self.put_wide(value & ((1 << k) - 1), k);
    }

    fn append(&mut self, other: &BitWriter) {
        other.words.iter().for_each(|&w| self.put(w, 64));
        self.put(other.acc, other.n);
    }

    fn clear(&mut self) {
        self.words.clear();
        (self.acc, self.n) = (0, 0);
    }

    fn byte_len(&self) -> usize {
        8 * self.words.len() + self.n.div_ceil(8) as usize
    }

    fn write_into(&self, out: &mut Vec<u8>) {
        self.words.iter().for_each(|w| out.extend_from_slice(&w.to_le_bytes()));
        out.extend_from_slice(&self.acc.to_le_bytes()[..self.n.div_ceil(8) as usize]);
    }

    fn put_varint(&mut self, mut value: u64) {
        loop {
            let byte = value & 0x7f;
            value >>= 7;
            self.put(byte | ((value != 0) as u64) << 7, 8);
            if value == 0 {
                return;
            }
        }
    }

}

struct BitReader<'a> {
    bytes: &'a [u8],
    pos: usize,
    acc: u64,
    n: u32,
}

impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        BitReader { bytes, pos: 0, acc: 0, n: 0 }
    }

    fn refill(&mut self) {
        let rest = &self.bytes[self.pos..];
        let mut word = [0u8; 8];
        let take = (((63 - self.n) >> 3) as usize).min(rest.len());
        word[..take].copy_from_slice(&rest[..take]);
        self.acc |= u64::from_le_bytes(word) << self.n;
        self.pos += take;
        self.n += 8 * take as u32;
    }

    fn get(&mut self, bits: u32) -> Wire<u64> {
        if self.n < bits {
            self.refill();
            if self.n < bits {
                return Err(WireError::Truncated);
            }
        }
        let value = self.acc & ((1 << bits) - 1);
        self.acc >>= bits;
        self.n -= bits;
        Ok(value)
    }

    fn get_wide(&mut self, bits: u32) -> Wire<u64> {
        if bits <= 32 {
            return self.get(bits);
        }
        let low = self.get(32)?;
        Ok(low | self.get(bits - 32)? << 32)
    }

    fn get_gamma(&mut self) -> Wire<u64> {
        let mut k = 0;
        while self.get(1)? == 0 {
            k += 1;
            ensure(k <= 40)?;
        }
        Ok(1 << k | self.get_wide(k)?)
    }

    fn get_varint(&mut self) -> Wire<u64> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let byte = self.get(8)?;
            value |= (byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(WireError::Malformed)
    }
}

struct Model {
    coded: bool,
    freq: [u16; SYMBOLS],
    cum: [u16; SYMBOLS],
    slot: Vec<u8>,
}

impl Model {
    fn raw() -> Model {
        Model { coded: false, freq: [0; SYMBOLS], cum: [0; SYMBOLS], slot: Vec::new() }
    }

    fn coded(freq: [u16; SYMBOLS]) -> Model {
        let mut cum = [0; SYMBOLS];
        for s in 1..SYMBOLS {
            cum[s] = cum[s - 1] + freq[s - 1];
        }
        Model { coded: true, freq, cum, slot: Vec::new() }
    }

    fn from_counts(counts: &[u64; SYMBOLS]) -> Model {
        let total: u64 = counts.iter().sum();
        let mut freq = [0u16; SYMBOLS];
        for (f, &c) in freq.iter_mut().zip(counts) {
            if c > 0 {
                *f = (c * SCALE as u64 / total).max(1) as u16;
            }
        }
        let sum: u32 = freq.iter().map(|&f| f as u32).sum();
        let largest = (0..SYMBOLS).max_by_key(|&s| (freq[s], std::cmp::Reverse(s))).unwrap();
        freq[largest] = (freq[largest] as i64 + SCALE as i64 - sum as i64) as u16;
        Model::coded(freq)
    }

    fn bits(&self, counts: &[u64; SYMBOLS]) -> f64 {
        let cost = |s: usize| (SCALE as f64 / self.freq[s] as f64).log2() + s as f64;
        (0..SYMBOLS).filter(|&s| counts[s] > 0).map(|s| counts[s] as f64 * cost(s)).sum()
    }

    fn write(&self, out: &mut BitWriter) {
        out.put(self.coded as u64, 1);
        if !self.coded {
            return;
        }
        let low = self.freq.iter().position(|&f| f > 0).unwrap();
        let high = self.freq.iter().rposition(|&f| f > 0).unwrap();
        out.put(low as u64, 6);
        out.put(high as u64, 6);
        self.freq[low..=high].iter().for_each(|&f| out.put_gamma(f as u64 + 1));
    }

    fn read(input: &mut BitReader) -> Wire<Model> {
        if input.get(1)? == 0 {
            return Ok(Model::raw());
        }
        let (low, high) = (input.get(6)? as usize, input.get(6)? as usize);
        ensure(low <= high && high < SYMBOLS)?;
        let mut freq = [0u16; SYMBOLS];
        for f in &mut freq[low..=high] {
            let v = input.get_gamma()? - 1;
            ensure(v <= SCALE as u64)?;
            *f = v as u16;
        }
        ensure(freq.iter().map(|&f| f as u32).sum::<u32>() == SCALE)?;
        let mut model = Model::coded(freq);
        model.slot = vec![0; SCALE as usize];
        for (s, (&c, &f)) in model.cum.iter().zip(&freq).enumerate() {
            model.slot[c as usize..][..f as usize].fill(s as u8);
        }
        Ok(model)
    }
}

struct RansEncoder {
    state: [u32; LANES],
    words: Vec<u16>,
}

impl Default for RansEncoder {
    fn default() -> Self {
        RansEncoder { state: [RANS_LOW; LANES], words: Vec::new() }
    }
}

impl RansEncoder {
    fn clear(&mut self) {
        self.state = [RANS_LOW; LANES];
        self.words.clear();
    }

    fn byte_len(&self) -> usize {
        4 * LANES + 2 * self.words.len()
    }

    fn write_into(&self, out: &mut Vec<u8>) {
        self.state.iter().for_each(|x| out.extend_from_slice(&x.to_le_bytes()));
        self.words.iter().rev().for_each(|w| out.extend_from_slice(&w.to_le_bytes()));
    }

    fn put(&mut self, lane: usize, model: &Model, symbol: usize) {
        self.step(lane, model.freq[symbol] as u32, model.cum[symbol] as u32);
    }

    fn step(&mut self, lane: usize, freq: u32, cum: u32) {
        let mut x = self.state[lane];
        if x as u64 >= (((RANS_LOW >> SCALE_BITS) as u64) << 16) * freq as u64 {
            self.words.push(x as u16);
            x >>= 16;
        }
        self.state[lane] = ((x / freq) << SCALE_BITS) + x % freq + cum;
    }

    fn put_run(&mut self, cells: &[u16], freq: &[u32], cum: &[u32]) {
        #[cfg(all(target_arch = "x86_64", target_feature = "avx512bw", target_feature = "avx512vl"))]
        unsafe {
            self.put_run_avx512(cells, freq, cum)
        };
        #[cfg(not(all(target_arch = "x86_64", target_feature = "avx512bw", target_feature = "avx512vl")))]
        for (i, &s) in cells.iter().enumerate().rev() {
            self.step(i & (LANES - 1), freq[s as usize], cum[s as usize]);
        }
    }

    #[cfg(all(target_arch = "x86_64", target_feature = "avx512bw", target_feature = "avx512vl"))]
    unsafe fn put_run_avx512(&mut self, cells: &[u16], freq: &[u32], cum: &[u32]) {
        use std::arch::x86_64::*;
        const _: () = assert!(LANES == 8 && RANS_LOW >> SCALE_BITS << 16 == 1 << 20);
        let n = cells.len();
        if n == 0 {
            return;
        }
        self.words.reserve(n + LANES);
        let (out, mut len) = (self.words.as_mut_ptr(), self.words.len());
        let reversed = _mm256_setr_epi32(7, 6, 5, 4, 3, 2, 1, 0);
        let mut x = unsafe { _mm256_loadu_si256(self.state.as_ptr() as *const __m256i) };
        for base in (0..n).step_by(LANES).rev() {
            let active = (u16::MAX >> (16 - (n - base).min(LANES))) as __mmask8;
            let at = unsafe { _mm_maskz_loadu_epi16(active, cells.as_ptr().add(base) as *const i16) };
            let idx = _mm256_cvtepu16_epi32(at);
            let f = unsafe { _mm256_mmask_i32gather_epi32::<4>(_mm256_set1_epi32(1), active, idx, freq.as_ptr() as *const i32) };
            let c = unsafe { _mm256_mmask_i32gather_epi32::<4>(_mm256_setzero_si256(), active, idx, cum.as_ptr() as *const i32) };
            let renorm = _mm256_mask_cmpge_epu32_mask(active, _mm256_srli_epi32::<20>(x), f);
            let low = _mm256_permutevar8x32_epi32(_mm256_and_si256(x, _mm256_set1_epi32(0xffff)), reversed);
            let emitted = _mm256_cvtepi32_epi16(_mm256_maskz_compress_epi32(renorm.reverse_bits(), low));
            unsafe { _mm_storeu_si128(out.add(len) as *mut __m128i, emitted) };
            len += renorm.count_ones() as usize;
            let y = _mm256_mask_srli_epi32::<16>(x, renorm, x);
            let q = _mm512_cvttpd_epu32(_mm512_div_pd(_mm512_cvtepu32_pd(y), _mm512_cvtepu32_pd(f)));
            let r = _mm256_sub_epi32(y, _mm256_mullo_epi32(q, f));
            x = _mm256_mask_mov_epi32(x, active, _mm256_add_epi32(_mm256_add_epi32(_mm256_slli_epi32::<12>(q), r), c));
        }
        unsafe { self.words.set_len(len) };
        unsafe { _mm256_storeu_si256(self.state.as_mut_ptr() as *mut __m256i, x) };
    }

}

struct RansDecoder<'a> {
    state: [u32; LANES],
    words: &'a [u8],
}

impl<'a> RansDecoder<'a> {
    fn new(bytes: &'a [u8]) -> Wire<Self> {
        let (head, words) = bytes.split_at_checked(4 * LANES).ok_or(WireError::Truncated)?;
        let mut state = [0; LANES];
        for (x, b) in state.iter_mut().zip(head.chunks_exact(4)) {
            *x = u32::from_le_bytes(b.try_into().unwrap());
        }
        Ok(RansDecoder { state, words })
    }

    fn get(&mut self, lane: usize, model: &Model) -> Wire<usize> {
        let x = self.state[lane];
        let slot = x & (SCALE - 1);
        let symbol = model.slot[slot as usize] as usize;
        let mut next = model.freq[symbol] as u32 * (x >> SCALE_BITS) + slot - model.cum[symbol] as u32;
        if next < RANS_LOW {
            let (word, rest) = self.words.split_first_chunk::<2>().ok_or(WireError::Truncated)?;
            next = next << 16 | u16::from_le_bytes(*word) as u32;
            self.words = rest;
        }
        self.state[lane] = next;
        Ok(symbol)
    }
}

pub struct Encoder {
    shape: BitWriter,
    cells: Vec<(u64, Role)>,
    counts: [[u64; SYMBOLS]; ROLES],
}

impl Default for Encoder {
    fn default() -> Self {
        Encoder { shape: BitWriter::default(), cells: Vec::new(), counts: [[0; SYMBOLS]; ROLES] }
    }
}

impl Encoder {
    pub fn len(&mut self, n: usize) {
        self.shape.put_varint(n as u64);
    }

    pub fn residue(&mut self, role: Role, v: u64) {
        self.counts[role as usize][octave(centred(v))] += 1;
        self.cells.push((v, role));
    }

    pub fn residues(&mut self, role: Role, vs: &[u64]) {
        vs.iter().for_each(|&v| self.residue(role, v));
    }

    /// NTT residues when full-range, `word - offset` when small.
    pub fn digest(&mut self, words: &Digest, fmt: DigitFormat) {
        match fmt.offset {
            0 => self.residues(Role::Fat, words),
            o => self.residues(Role::Slim, &sub_scalar(words, o)),
        }
    }

    /// Sent as coefficients when that saves more than a bit per coefficient.
    pub fn ring_slice(&mut self, role: Role, els: &[RingElement]) {
        let held = els.first().map_or(Representation::IncompleteNTT, |e| e.representation);
        assert!(els.iter().all(|e| e.representation == held), "one representation per slice");
        let cost = |els: &[RingElement]| els.iter().flat_map(|e| &e.v).map(|&v| octave(centred(v))).sum::<usize>();
        let coefficients: Vec<RingElement> = els
            .iter()
            .map(|e| {
                let mut c = e.clone();
                c.to_representation(Representation::Coefficients);
                c
            })
            .collect();
        let flip = cost(&coefficients) + els.len() * DEGREE < cost(els);
        self.len(els.len());
        self.shape.put(held as u64, 2);
        self.shape.put(flip as u64, 1);
        for e in if flip { &coefficients } else { els } {
            self.residues(role, &e.v);
        }
    }

    pub fn ring(&mut self, role: Role, el: &RingElement) {
        self.ring_slice(role, std::slice::from_ref(el));
    }

    pub fn finish(self) -> Vec<u8> {
        let bits = residue_bits();
        let mut head = BitWriter::default();
        let models = models(&self.counts, &mut head);
        let mut raw = BitWriter::default();
        let mut symbols = Vec::with_capacity(self.cells.len());
        for &(v, role) in &self.cells {
            if !models[role as usize].coded {
                raw.put_wide(v, bits);
                continue;
            }
            let c = centred(v);
            let b = octave(c);
            symbols.push((b, role));
            if b > 0 {
                raw.put_wide(field(c, b), b as u32);
            }
        }
        let mut rans = RansEncoder { state: [RANS_LOW; LANES], words: Vec::with_capacity(symbols.len() / 2) };
        for (i, &(b, role)) in symbols.iter().enumerate().rev() {
            rans.put(i % LANES, &models[role as usize], b);
        }
        let mut out = Vec::new();
        assemble(&head, &self.shape, &rans, &raw, &mut out);
        out
    }
}

fn field(c: i64, b: usize) -> u64 {
    (c.unsigned_abs() - (1 << (b - 1))) | ((c < 0) as u64) << (b - 1)
}

fn models(counts: &[[u64; SYMBOLS]; ROLES], head: &mut BitWriter) -> Vec<Model> {
    let bits = residue_bits();
    counts
        .iter()
        .map(|counts| {
            let total: u64 = counts.iter().sum();
            let model = if total > 0 { Model::from_counts(counts) } else { Model::raw() };
            let raw = (total * bits as u64) as f64;
            let coded = total > 0 && 0.98 * raw > model.bits(counts) + (16 * SYMBOLS) as f64;
            let model = if coded { model } else { Model::raw() };
            model.write(head);
            model
        })
        .collect()
}

fn assemble(head: &BitWriter, shape: &BitWriter, rans: &RansEncoder, raw: &BitWriter, out: &mut Vec<u8>) {
    out.reserve(13 + head.byte_len() + shape.byte_len() + rans.byte_len() + raw.byte_len());
    out.push(VERSION);
    for len in [head.byte_len(), shape.byte_len(), rans.byte_len()] {
        out.extend_from_slice(&(len as u32).to_le_bytes());
    }
    head.write_into(out);
    shape.write_into(out);
    rans.write_into(out);
    raw.write_into(out);
}

pub struct Block {
    role: Role,
    counts: [u64; SYMBOLS],
    symbols: Vec<u8>,
    values: Vec<u64>,
    fields: Option<BitWriter>,
}

impl Block {
    pub fn new(role: Role, values: Vec<u64>) -> Block {
        let mut counts = [0; SYMBOLS];
        let symbols = values
            .iter()
            .map(|&v| {
                let b = octave(centred(v));
                counts[b] += 1;
                b as u8
            })
            .collect();
        Block { role, counts, symbols, values, fields: None }
    }

    pub fn shared(role: Role, values: Vec<u64>) -> Block {
        let mut block = Block::new(role, values);
        let mut fields = BitWriter::default();
        block.write_fields(&mut fields);
        block.fields = Some(fields);
        block
    }

    fn write_fields(&self, raw: &mut BitWriter) {
        for (&v, &b) in self.values.iter().zip(&self.symbols) {
            if b > 0 {
                raw.put(field(centred(v), b as usize), b as u32);
            }
        }
    }

    fn write(&self, coded: bool, raw: &mut BitWriter) {
        match (coded, &self.fields) {
            (true, Some(fields)) => raw.append(fields),
            (true, None) => self.write_fields(raw),
            (false, _) => self.values.iter().for_each(|&v| raw.put(v, residue_bits())),
        }
    }
}

#[derive(Default)]
pub struct Messages {
    head: BitWriter,
    shape: BitWriter,
    raw: BitWriter,
    rans: RansEncoder,
    cells: Vec<u16>,
    out: Vec<u8>,
}

impl Messages {
    pub fn write(&mut self, lens: &[usize], blocks: &[&Block]) -> &[u8] {
        let mut counts = [[0; SYMBOLS]; ROLES];
        for b in blocks {
            counts[b.role as usize].iter_mut().zip(&b.counts).for_each(|(c, &n)| *c += n);
        }
        self.head.clear();
        let models = models(&counts, &mut self.head);
        self.shape.clear();
        lens.iter().for_each(|&n| self.shape.put_varint(n as u64));
        self.raw.clear();
        blocks.iter().for_each(|b| b.write(models[b.role as usize].coded, &mut self.raw));
        let (mut freq, mut cum) = ([1; ROLES * SYMBOLS], [0; ROLES * SYMBOLS]);
        for (r, m) in models.iter().enumerate().filter(|(_, m)| m.coded) {
            freq[r * SYMBOLS..][..SYMBOLS].iter_mut().zip(&m.freq).for_each(|(f, &m)| *f = m as u32);
            cum[r * SYMBOLS..][..SYMBOLS].iter_mut().zip(&m.cum).for_each(|(c, &m)| *c = m as u32);
        }
        self.cells.clear();
        for b in blocks.iter().filter(|b| models[b.role as usize].coded) {
            let at = (b.role as usize * SYMBOLS) as u16;
            self.cells.extend(b.symbols.iter().map(|&s| at + s as u16));
        }
        self.rans.clear();
        self.rans.put_run(&self.cells, &freq, &cum);
        self.out.clear();
        assemble(&self.head, &self.shape, &self.rans, &self.raw, &mut self.out);
        &self.out
    }
}

pub struct Decoder<'a> {
    shape: BitReader<'a>,
    raw: BitReader<'a>,
    rans: RansDecoder<'a>,
    models: Vec<Model>,
    index: usize,
}

impl<'a> Decoder<'a> {
    pub fn new(bytes: &'a [u8]) -> Wire<Self> {
        let (&version, rest) = bytes.split_first().ok_or(WireError::Truncated)?;
        ensure(version == VERSION)?;
        let (lens, mut rest) = rest.split_at_checked(12).ok_or(WireError::Truncated)?;
        let mut part = |i: usize| {
            let len = u32::from_le_bytes(lens[4 * i..][..4].try_into().unwrap()) as usize;
            let (p, r) = rest.split_at_checked(len).ok_or(WireError::Truncated)?;
            rest = r;
            Ok::<_, WireError>(p)
        };
        let (head, shape, rans) = (part(0)?, part(1)?, part(2)?);
        let mut head = BitReader::new(head);
        let models = (0..ROLES).map(|_| Model::read(&mut head)).collect::<Wire<_>>()?;
        Ok(Decoder {
            shape: BitReader::new(shape),
            raw: BitReader::new(rest),
            rans: RansDecoder::new(rans)?,
            models,
            index: 0,
        })
    }

    pub fn len(&mut self) -> Wire<usize> {
        Ok(self.shape.get_varint()? as usize)
    }

    pub fn expect(&mut self, n: usize) -> Wire<()> {
        ensure(self.len()? == n)
    }

    pub fn residues(&mut self, role: Role, out: &mut [u64]) -> Wire<()> {
        let model = &self.models[role as usize];
        for slot in out {
            *slot = if !model.coded {
                let v = self.raw.get_wide(residue_bits())?;
                ensure(v < Q)?;
                v
            } else {
                let b = self.rans.get(self.index % LANES, model)?;
                self.index += 1;
                if b == 0 {
                    0
                } else {
                    let field = self.raw.get_wide(b as u32)?;
                    let magnitude = 1 << (b - 1) | field & ((1 << (b - 1)) - 1);
                    ensure(magnitude <= Q / 2)?;
                    if field >> (b - 1) != 0 { Q - magnitude } else { magnitude }
                }
            };
        }
        Ok(())
    }

    pub fn digest(&mut self, fmt: DigitFormat) -> Wire<Digest> {
        let mut words = [0; DEGREE];
        if fmt.offset == 0 {
            self.residues(Role::Fat, &mut words)?;
            return Ok(words);
        }
        self.residues(Role::Slim, &mut words)?;
        let words = add_scalar(&words, fmt.offset);
        ensure(words.iter().all(|&w| w < 1 << fmt.used))?;
        Ok(words)
    }

    pub fn ring_slice(&mut self, role: Role) -> Wire<Vec<RingElement>> {
        let len = self.len()?;
        ensure(len <= MAX_RING)?;
        let held = match self.shape.get(2)? {
            0 => Representation::Coefficients,
            1 => Representation::StridedCoefficients,
            2 => Representation::IncompleteNTT,
            _ => Representation::HomogenizedFieldExtensions,
        };
        let sent = if self.shape.get(1)? != 0 { Representation::Coefficients } else { held };
        (0..len)
            .map(|_| {
                let mut e = RingElement::new(sent);
                self.residues(role, &mut e.v)?;
                e.to_representation(held);
                Ok(e)
            })
            .collect()
    }

    pub fn ring(&mut self, role: Role) -> Wire<RingElement> {
        let mut els = self.ring_slice(role)?;
        ensure(els.len() == 1)?;
        Ok(els.pop().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(vs: &[u64], role: Role) -> usize {
        let mut e = Encoder::default();
        e.len(vs.len());
        e.residues(role, vs);
        let bytes = e.finish();
        let mut d = Decoder::new(&bytes).unwrap();
        let mut back = vec![0; d.len().unwrap()];
        d.residues(role, &mut back).unwrap();
        assert_eq!(back, vs);
        bytes.len()
    }

    #[test]
    fn residues_roundtrip_at_their_scale() {
        let mut st = 7;
        let uniform: Vec<u64> = (0..4096).map(|_| crate::sampler::splitmix(&mut st) % Q).collect();
        let small: Vec<u64> = uniform.iter().map(|&u| (u % 2001 + Q - 1000) % Q).collect();
        let zeros = vec![0; 4096];
        let (u, s, z) = (roundtrip(&uniform, Role::Leaf), roundtrip(&small, Role::Slim), roundtrip(&zeros, Role::Norm));
        assert!(u * 8 <= 4096 * 51, "uniform residues cost {} bits each", u * 8 / 4096);
        assert!(s * 8 <= 4096 * 13, "values in [-1000, 1000] cost {} bits each", s * 8 / 4096);
        assert!(z < 100, "zeros cost {z} bytes");
    }

    #[test]
    fn shared_blocks_write_what_the_encoder_writes() {
        let mut st = 0xB10C;
        let mut draw = |kind: u64, n: usize| -> Vec<u64> {
            (0..n)
                .map(|_| {
                    let u = crate::sampler::splitmix(&mut st);
                    match kind {
                        0 => u % Q,
                        1 => (u % 2001 + Q - 1000) % Q,
                        2 => 0,
                        _ => [0, 1, Q - 1, Q / 2, Q / 2 + 1, u % Q][(u >> 60) as usize % 6],
                    }
                })
                .collect()
        };
        let roles = [Role::Leaf, Role::Fat, Role::Slim, Role::Norm];
        let mut out = Messages::default();
        let mut seen = std::collections::HashSet::new();
        for trial in 0..64u64 {
            let blocks: Vec<Block> = (0..1 + trial % 5)
                .map(|i| {
                    let (role, values) = (roles[((trial + i) % 4) as usize], draw((trial / 4 + i) % 4, 1 + (37 * (trial + i) % 300) as usize));
                    if (trial + i) % 2 == 0 { Block::shared(role, values) } else { Block::new(role, values) }
                })
                .collect();
            let lens = [trial as usize, 1, 300, 1 << 20];
            let mut e = Encoder::default();
            lens.iter().for_each(|&n| e.len(n));
            blocks.iter().for_each(|b| e.residues(b.role, &b.values));
            let models = models(&e.counts, &mut BitWriter::default());
            seen.extend(blocks.iter().map(|b| (b.role as usize, models[b.role as usize].coded)));
            let refs: Vec<&Block> = blocks.iter().collect();
            assert_eq!(out.write(&lens, &refs), e.finish(), "trial {trial}");
        }
        assert!(roles.iter().all(|&r| seen.contains(&(r as usize, true)) && seen.contains(&(r as usize, false))));
    }

    #[test]
    fn a_run_of_cells_codes_as_its_symbols_one_by_one() {
        let mut st = 0x7A45;
        for trial in 0..200usize {
            let mut counts = [0u64; SYMBOLS];
            let used = 1 + trial % 7;
            for s in 0..used {
                counts[(s * 11 + trial) % SYMBOLS] = 1 + crate::sampler::splitmix(&mut st) % (1 << (trial % 20));
            }
            let model = Model::from_counts(&counts);
            let present: Vec<usize> = (0..SYMBOLS).filter(|&s| counts[s] > 0).collect();
            let cells: Vec<u16> = (0..trial * 3).map(|_| present[(crate::sampler::splitmix(&mut st) % present.len() as u64) as usize] as u16).collect();
            let freq: Vec<u32> = model.freq.iter().map(|&f| f.max(1) as u32).collect();
            let cum: Vec<u32> = model.cum.iter().map(|&c| c as u32).collect();
            let (mut run, mut one) = (RansEncoder::default(), RansEncoder::default());
            run.put_run(&cells, &freq, &cum);
            for (i, &s) in cells.iter().enumerate().rev() {
                one.put(i % LANES, &model, s as usize);
            }
            assert_eq!((run.state, &run.words), (one.state, &one.words), "trial {trial}");
        }
    }

    #[test]
    fn frames_split_back_and_reject_leftovers() {
        let bytes = frame([&[1, 2][..], &[], &[3]]);
        assert_eq!(sections::<3>(&bytes), Ok([&[1, 2][..], &[], &[3]]));
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(sections::<3>(&longer), Err(WireError::Malformed));
        assert_eq!(sections::<3>(&bytes[..bytes.len() - 1]), Err(WireError::Truncated));
    }
}
