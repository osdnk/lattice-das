//! Every parameter of the DAS instance, built once and passed by reference.
//! Independent parameters are fields; everything they determine is a method.

// Read by the modules still to be ported.
#![allow(dead_code)]

use rokoko::common::config::{DEGREE, MOD_Q, NOF_BATCHES, SLOT_DEGREE};
use rokoko::common::short_challenge::TAU;

use crate::group_norm::root_bound;

const _: () = assert!(
    DEGREE == 128 && SLOT_DEGREE == 4 && MOD_Q == 1125899906842177 && TAU == 31 && NOF_BATCHES == 3,
    "rokoko is built for a ring other than rings/n128_d4.toml (ROKOKO_RING in .cargo/config.toml)"
);

pub const SECURITY_BITS: u8 = 128;

/// `stride` planes are stored, `used` of them can be nonzero, `offset` is added
/// before decomposition so that a balanced-small digest needs fewer planes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DigitFormat {
    pub stride: usize,
    pub used: usize,
    pub offset: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub name: &'static str,
    pub q: u64,
    /// `R_q = Z_q[X]/(X^degree + 1)`.
    pub degree: usize,
    pub rows: usize,
    /// `M = 2^m_log` message symbols per row; the RS code has rate 1/2.
    pub m_log: u32,
    /// Decomposition factor: a data entry is `k` balanced base-`2^base_log` digits.
    pub k: usize,
    pub base_log: u32,
    /// Binary digits per hash output; `>= 50` are always zero.
    pub d_bin: usize,
    /// `A1`/`A2` entries are uniform in `[-(p-1)/2, (p-1)/2]` for these odd primes, priced in
    /// linf_hardness.ipynb.
    pub a1_prime: u64,
    pub a2_prime: u64,
    /// Stored planes of an `A1`/`A2` digest.
    pub small_stride: usize,
    /// Leaf columns per group whose squared ℓ2 norm is certified: `2^group_log`.
    pub group_log: u32,
    /// The cap on a leaf group's squared norm is `group_bound() / norm_cap_div`, and every group's slack
    /// fills it up to exactly the cap. Completeness assumes random-looking data, whose largest group
    /// measures ≈ 0.30 of the worst case, so `3` leaves ≈ 10% headroom; the prover refuses data whose
    /// largest group is over the cap.
    pub norm_cap_div: u64,
    /// Squares in each group's slack.
    pub norm_squares: usize,
    /// Repetitions of the group-norm check.
    pub norm_reps: usize,
    pub n_nodes: usize,
    /// Tolerated fraction `eps_num / eps_den` of colluding nodes.
    pub eps_num: usize,
    pub eps_den: usize,
    pub lambda: usize,
    /// Full-DAS up- and download bandwidths, `10^6` bit/s.
    pub upload_mbps: f64,
    pub download_mbps: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self::data_50()
    }
}

impl Config {
    fn base() -> Self {
        Self {
            name: "custom",
            q: MOD_Q,
            degree: DEGREE,
            rows: 1 << 10,
            m_log: 13,
            k: 8,
            base_log: 7,
            d_bin: 64,
            a1_prime: 4093,
            a2_prime: 541,
            small_stride: 32,
            group_log: 0,
            norm_cap_div: 3,
            norm_squares: 128,
            norm_reps: 3,
            n_nodes: 10_000,
            eps_num: 1,
            eps_den: 100,
            lambda: 40,
            upload_mbps: 200.0,
            download_mbps: 50.0,
        }
    }

    fn validated(self) -> Self {
        self.validate();
        self
    }

    /// 12.5 MB.
    pub fn data_12() -> Self {
        Self { name: "data_12", rows: 1 << 10, m_log: 11, ..Self::base() }.validated()
    }

    /// 50 MB.
    pub fn data_50() -> Self {
        Self { name: "data_50", rows: 1 << 14, m_log: 9, ..Self::base() }.validated()
    }

    /// 100 MB.
    pub fn data_100() -> Self {
        Self { name: "data_100", rows: 1 << 15, m_log: 9, ..Self::base() }.validated()
    }

    /// 200 MB.
    pub fn data_200() -> Self {
        Self { name: "data_200", rows: 1 << 15, m_log: 10, ..Self::base() }.validated()
    }

    pub fn named(name: &str) -> Self {
        match name {
            "data_12" => Self::data_12(),
            "data_50" => Self::data_50(),
            "data_100" => Self::data_100(),
            "data_200" => Self::data_200(),
            _ => panic!("unknown config {name:?}; expected data_12, data_50, data_100 or data_200"),
        }
    }
}

impl Config {
    #[inline]
    pub fn m(&self) -> usize {
        1 << self.m_log
    }

    #[inline]
    pub fn l_log(&self) -> u32 {
        self.m_log + 1
    }

    #[inline]
    pub fn l(&self) -> usize {
        1 << self.l_log()
    }

    #[inline]
    pub fn blocks(&self) -> usize {
        self.rows * self.k / self.degree
    }

    #[inline]
    pub fn q_bits(&self) -> usize {
        self.q.ilog2() as usize + 1
    }

    #[inline]
    pub fn data_bits(&self) -> u64 {
        self.rows as u64 * self.m() as u64 * self.q_bits() as u64
    }

    /// Symbols uniform mod q, rate 1/2.
    #[inline]
    pub fn codeword_bytes(&self) -> u64 {
        self.rows as u64 * self.l() as u64 * self.q_bits() as u64 / 8
    }

    /// `B`: every coefficient of a group of `2^group_log` leaf columns at the extreme balanced digit.
    #[inline]
    pub fn group_bound(&self) -> u64 {
        let max = 1u64 << (self.base_log - 1);
        (self.blocks() << self.group_log) as u64 * self.degree as u64 * max * max
    }

    /// The certified bound on each group's squared norm, and the public target its slack fills up to.
    #[inline]
    pub fn norm_cap(&self) -> u64 {
        self.group_bound() / self.norm_cap_div
    }

    /// `A0` stays uniform mod q, so layer 1 is full-range.
    #[inline]
    pub fn a0_digits(&self) -> DigitFormat {
        DigitFormat { stride: self.d_bin, used: self.q_bits(), offset: 0 }
    }

    /// The fewest planes with `2^(used-1) ≥ 15.68σ` for a digest of `planes` bits.
    fn small_digits(&self, p: u64, planes: usize) -> DigitFormat {
        let sigma = ((planes * self.degree) as f64 / 2.0 * (p * p - 1) as f64 / 12.0).sqrt();
        let used = (15.68 * sigma).log2().ceil() as usize + 1;
        DigitFormat { stride: self.small_stride, used, offset: 1 << (used - 1) }
    }

    /// Level 2: two rank-2 level-1 nodes.
    pub fn a1_digits(&self) -> DigitFormat {
        self.small_digits(self.a1_prime, 4 * self.a0_digits().used)
    }

    /// Levels 3 and up, and the root: two children, the wider of an `A1` and an `A2` digest.
    pub fn a2_digits(&self) -> DigitFormat {
        let a1 = self.a1_digits().used;
        let at = |children: usize| self.small_digits(self.a2_prime, 2 * children.max(a1));
        at((1..).find(|&u| at(u).used <= u).unwrap())
    }

    /// Level 0 is the leaves and has none.
    #[inline]
    pub fn digits_at(&self, level: usize) -> DigitFormat {
        match level {
            0 => panic!("the leaf layer is not a digest"),
            1 => self.a0_digits(),
            2 => self.a1_digits(),
            _ => self.a2_digits(),
        }
    }

    fn path_quotient(&self) -> f64 {
        let (m, t) = (self.m(), self.n_nodes * self.eps_num / self.eps_den);
        (log2_binom(self.n_nodes, t) + log2_binom(2 * m, m - 1) + self.lambda as f64) / t as f64
    }

    /// Merkle paths (codeword columns) the sampler must open.
    pub fn required_paths(&self) -> usize {
        self.path_quotient().ceil() as usize
    }

    pub fn validate(&self) {
        assert_eq!((self.q, self.degree), (MOD_Q, DEGREE), "rokoko is built for another ring");
        assert!(self.rows.is_multiple_of(self.degree), "rows must be a multiple of the ring degree");
        assert!(self.blocks().is_power_of_two() && self.l().is_power_of_two());
        let small = self.a1_digits().used.max(self.a2_digits().used);
        assert!(small <= self.small_stride && self.small_stride.is_power_of_two());
        let a0 = self.a0_digits();
        assert!(a0.used <= a0.stride && a0.stride.is_power_of_two());
        assert!(self.group_log < self.l_log(), "a norm group must leave at least two groups");
        assert!(self.norm_cap_div >= 1, "the norm cap divisor must be at least 1");
        assert!((4..=self.degree).contains(&self.norm_squares), "a slack is a sum of 4 to degree squares");
        assert!((1..=32).contains(&self.norm_reps), "rokoko combines 1 to 32 repetitions");
        assert!(root_bound(self.norm_cap(), self.norm_squares) <= i16::MAX as u64, "slack roots overflow i16");
        let bandwidths = [self.upload_mbps, self.download_mbps];
        assert!(bandwidths.iter().all(|&b| b.is_finite() && b > 0.0), "bandwidths must be positive");
    }
}

/// `log2 C(a, b)` by summation; error ~1e-11 at these sizes.
fn log2_binom(a: usize, b: usize) -> f64 {
    (0..b).map(|i| ((a - i) as f64).log2() - ((i + 1) as f64).log2()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets() {
        let kb = |c: Config| c.data_bits() / 8 / 1024;
        assert_eq!(kb(Config::data_12()), 12800);
        assert_eq!(kb(Config::data_50()), 51200);
        assert_eq!(kb(Config::data_100()), 102400);
        assert_eq!(kb(Config::data_200()), 204800);
        assert_eq!(Config::default(), Config::data_50());
    }

    #[test]
    fn codeword_and_bandwidths() {
        for c in [Config::data_12(), Config::data_50(), Config::data_100(), Config::data_200()] {
            assert_eq!(c.codeword_bytes(), c.data_bits() / 4);
            assert_eq!((c.upload_mbps, c.download_mbps), (200.0, 50.0));
        }
        assert_eq!(Config::data_50().codeword_bytes(), 100 << 20);
    }

    #[test]
    #[should_panic(expected = "bandwidths must be positive")]
    fn zero_bandwidth_is_refused() {
        Config { download_mbps: 0.0, ..Config::default() }.validate();
    }

    #[test]
    fn membership_reaches_the_security_level() {
        for c in [Config::data_12(), Config::data_50(), Config::data_100(), Config::data_200()] {
            let degree = c.l() - c.m() - 1 + (c.rows / c.degree).ilog2() as usize;
            let bits = SLOT_DEGREE as f64 * (c.q as f64).log2() - (degree as f64).log2();
            assert!(bits >= SECURITY_BITS as f64, "{}: {bits:.1} bits", c.name);
        }
    }
}
