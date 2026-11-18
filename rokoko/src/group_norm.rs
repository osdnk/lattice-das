//! Exact per-group ℓ2 bounds on a committed vector, as one rokoko claim.
//!
//! **Statement.** A region `data` of the committed vector splits into `G` aligned groups `W_g` of
//! `2^group_log` consecutive ring elements, and every group has `‖W_g‖² ≤ E`: its squared centered
//! coefficients sum to at most a public target `E`.
//!
//! **Protocol.** Before committing, the prover writes the slack `s_g` at index `g` of a `G`-element
//! region `slack`: its first `squares` coefficients are roots of `E − ‖W_g‖²` ([`sum_of_squares`]),
//! the rest zero, so `‖W_g‖² + ‖s_g‖² = E`. After the commitment the transcript draws
//! `ρ_1, …, ρ_reps ∈ Z_q^{log G}`, and the prover ships `T_r = Σ_g eq(ρ_r, g) S_g`, where
//! `S_g = Σ_{i ∈ g} w_i·w̄_i + s_g·s̄_g`. The transcript absorbs the `T_r` and draws ring `c_r`,
//! and one claim `Σ_r c_r·(eq(ρ_r)·w·w̄ over data and slack) = Σ_r c_r·T_r` ties them to the
//! witness. As `Σ_g eq(ρ, g) = 1`, the verifier checks `ct(T_r) = E (mod q)`.
//!
//! **Soundness.** A `Z_q` scalar passes through the constant term, `ct(γ·S) = γ·ct(S)`, and
//! `ct(S_g) = ‖W_g‖² + ‖s_g‖²`. `E` is public and the witness is fixed before `ρ_r` is drawn, so if
//! some `ct(S_g) ≠ E` the nonzero multilinear `Σ_g eq(ρ_r, g)(ct(S_g) − E)` vanishes with probability
//! at most `log G / q` per repetition. A sum of squares is non-negative, so `ct(S_g) = E` gives
//! `‖W_g‖² ≤ E`. Premise: every `‖W_g‖² + ‖s_g‖²` is below `q` as an integer, e.g. through the
//! proof system's certified ℓ2 bound on the whole witness.
//!
//! ```ignore
//! let norms = GroupNorm::new(data, group_log, target, slack, 128, 3);
//! let energies = norms.norms(&w[data.range()]);
//! for (g, roots) in norms.roots(&energies).chunks(128).enumerate() {
//!     w[slack.start() + g] = slack_element(roots);
//! }
//! // commit and absorb the commitment; then, at the same transcript state on both sides:
//! let draw = norms.draw(&mut transcript);
//! let values = norms.values(&w, &draw); // the verifier takes the shipped ones instead
//! claims.push(norms.claim(&draw, &values, &mut transcript));
//! // the verifier, besides verify_claims:
//! draw.check(&values);
//! ```

use rokoko::common::arithmetic::centered_i16_from_u64_mod_q;
use rokoko::common::config::{DEGREE, MOD_Q};
use rokoko::common::ring_arithmetic::{Representation, RingElement};
use rokoko::hexl::bindings::{eltwise_fma_mod, eltwise_sub_mod, sub_mod};
use rokoko::protocol::project_coarse::Signed16RingElement;
use rokoko::protocol::snark::{combination, eq, witness_in, Claim, ClaimExpr, Region, Transcript, Vars};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupNorm {
    data: Region,
    group_log: u32,
    target: u64,
    slack: Region,
    squares: usize,
    reps: usize,
}

/// The `ρ_r` of one proof, and `E`, the constant term each `T_r` must have.
pub struct Draw {
    points: Vec<Vec<u64>>,
    target: u64,
}

impl GroupNorm {
    pub fn new(data: Region, group_log: u32, target: u64, slack: Region, squares: usize, reps: usize) -> GroupNorm {
        let width = |r: Region| r.prefix().length + r.vars().len();
        assert_eq!(width(data), width(slack), "data and slack index different witnesses");
        assert!(data.range().end <= slack.start() || slack.range().end <= data.start(), "data and slack overlap");
        assert!(group_log as usize <= data.vars().len(), "a group is longer than the data");
        assert_eq!(slack.len(), data.len() >> group_log, "the slack holds one element per group");
        assert!((4..=DEGREE).contains(&squares), "a slack is a sum of 4 to DEGREE squares");
        assert!((1..=32).contains(&reps), "rokoko combines 1 to 32 repetitions");
        assert!(root_bound(target, squares) <= i16::MAX as u64, "slack roots below {target} overflow i16");
        GroupNorm { data, group_log, target, slack, squares, reps }
    }

    pub fn data(&self) -> Region {
        self.data
    }

    pub fn slack(&self) -> Region {
        self.slack
    }

    pub fn group_len(&self) -> usize {
        1 << self.group_log
    }

    pub fn squares(&self) -> usize {
        self.squares
    }

    /// `‖W_g‖²` of each group of `data`, the region's elements.
    #[allow(dead_code)]
    pub fn norms(&self, data: &[RingElement]) -> Vec<u64> {
        assert_eq!(data.len(), self.data.len());
        data.chunks(self.group_len()).map(|g| energy(g).constant_term_from_incomplete_ntt()).collect()
    }

    /// `norms` from the region's `prepare_i16_witness` form.
    pub fn norms_i16(&self, data: &[Signed16RingElement]) -> Vec<u64> {
        assert_eq!(data.len(), self.data.len());
        data.chunks(self.group_len())
            .map(|g| g.iter().flat_map(|x| x.0).map(|c| (c as i64 * c as i64) as u64).sum())
            .collect()
    }

    /// The `squares` roots of each `E − norms[g]`, group after group.
    pub fn roots(&self, norms: &[u64]) -> Vec<u16> {
        assert_eq!(norms.len(), self.slack.len());
        let mut roots = Vec::with_capacity(norms.len() * self.squares);
        let mut batch = vec![0; ROOT_BATCH * self.squares];
        for (b, norms) in norms.chunks(ROOT_BATCH).enumerate() {
            let rests: Vec<u64> = norms.iter().enumerate().map(|(i, &n)| {
                let g = b * ROOT_BATCH + i;
                assert!(n <= self.target, "group {g} has norm² {n} over the target {}", self.target);
                self.target - n
            }).collect();
            let batch = &mut batch[..rests.len() * self.squares];
            sums_of_squares(&rests, self.squares, batch);
            roots.extend(batch.iter().map(|&x| u16::try_from(x).expect("slack root overflows u16")));
        }
        roots
    }

    /// Draws `ρ_1, …, ρ_reps`: after the commitment, at the same transcript state on both sides.
    pub fn draw(&self, hw: &mut Transcript) -> Draw {
        let points = (0..self.reps).map(|_| scalars(hw, self.slack.vars().len())).collect();
        Draw { points, target: self.target }
    }

    /// The prover's `T_r` over the committed vector `witness`.
    pub fn values(&self, witness: &[RingElement], draw: &Draw) -> Vec<RingElement> {
        let data = witness[self.data.range()].chunks(self.group_len());
        let sums: Vec<RingElement> = data
            .zip(&witness[self.slack.range()])
            .map(|(group, s)| energy(group.iter().chain([s])))
            .collect();
        draw.points
            .iter()
            .map(|rho| {
                let mut t = RingElement::zero(Representation::IncompleteNTT);
                for (s, g) in sums.iter().zip(eq_table(rho)) {
                    let addend = t.v;
                    // SAFETY: all three span `DEGREE` words, and `t.v` is read through its copy only.
                    unsafe { eltwise_fma_mod(t.v.as_mut_ptr(), s.v.as_ptr(), g, addend.as_ptr(), DEGREE as u64, MOD_Q) };
                }
                t
            })
            .collect()
    }

    /// Absorbs the `T_r`, draws the ring `c_r`, and states `Σ_r c_r·T_r` as one claim.
    pub fn claim(&self, draw: &Draw, values: &[RingElement], hw: &mut Transcript) -> Claim {
        assert_eq!(values.len(), self.reps, "one value per repetition");
        hw.update_with_ring_element_slice(values);
        let mut cs = vec![RingElement::zero(Representation::IncompleteNTT); self.reps];
        hw.sample_ring_element_vec_into(&mut cs);
        let mut value = RingElement::zero(Representation::IncompleteNTT);
        let mut term = value.clone();
        for (c, t) in cs.iter().zip(values) {
            term *= (c, t);
            value += &term;
        }
        let weight = |at: Vars| {
            let parts = cs.iter().zip(&draw.points).map(|(c, rho)| (c.clone(), vec![eq(&rho[..]).on(at)]));
            combination(parts.collect()).on(at)
        };
        let group = self.data.vars().leading(self.data.vars().len() - self.group_log as usize);
        let squared = |r: Region| witness_in(r) * witness_in(r).conjugate();
        let expr: ClaimExpr = weight(group) * squared(self.data) + weight(self.slack.vars()) * squared(self.slack);
        Claim::sums_to(expr, value)
    }
}

impl Draw {
    /// Panics unless every `ct(T_r) = E`.
    pub fn check(&self, values: &[RingElement]) {
        assert_eq!(values.len(), self.points.len(), "one value per repetition");
        for (r, t) in values.iter().enumerate() {
            assert_eq!(t.representation, Representation::IncompleteNTT, "group norm value {r} is not in NTT form");
            let got = t.constant_term_from_incomplete_ntt();
            assert_eq!(got, self.target, "group norm repetition {r}: ct(T) = {got}, want {}", self.target);
        }
    }
}

/// `Σ x·x̄` over `xs`, whose constant term is their squared ℓ2 norm.
fn energy<'a>(xs: impl IntoIterator<Item = &'a RingElement>) -> RingElement {
    let zero = || RingElement::zero(Representation::IncompleteNTT);
    let (mut acc, mut conj, mut prod) = (zero(), zero(), zero());
    for x in xs {
        x.conjugate_into(&mut conj);
        prod *= (x, &conj);
        acc += &prod;
    }
    acc
}

/// `n` uniform scalars mod q, the words of transcript-drawn ring elements.
fn scalars(hw: &mut Transcript, n: usize) -> Vec<u64> {
    let mut words = vec![RingElement::zero(Representation::IncompleteNTT); n.div_ceil(DEGREE)];
    hw.sample_ring_element_vec_into(&mut words);
    words.iter().flat_map(|x| x.v).take(n).collect()
}

/// `eq(point, g)` for every `g`, `point[0]` on the top bit as rokoko's `eq` reads it.
fn eq_table(point: &[u64]) -> Vec<u64> {
    let mut table = vec![0; 1 << point.len()];
    let mut prev = vec![0; table.len() / 2];
    table[0] = 1;
    for (i, &a) in point.iter().rev().enumerate() {
        let (lo, hi) = table[..2 << i].split_at_mut(1 << i);
        let prev = &mut prev[..1 << i];
        prev.copy_from_slice(lo);
        // SAFETY: `lo`, `hi`, `prev` are disjoint, `1 << i` words each.
        unsafe {
            eltwise_fma_mod(lo.as_mut_ptr(), prev.as_ptr(), sub_mod(0, a, MOD_Q), prev.as_ptr(), 1 << i, MOD_Q);
            eltwise_sub_mod(hi.as_mut_ptr(), prev.as_ptr(), lo.as_ptr(), 1 << i, MOD_Q);
        }
    }
    table
}

fn strided(roots: &[u16]) -> RingElement {
    assert!(roots.len() <= DEGREE, "more roots than coefficients");
    assert!(roots.iter().all(|&r| i16::try_from(r).is_ok()), "slack root overflows i16");
    let mut x = RingElement::zero(Representation::Coefficients);
    x.v.iter_mut().zip(roots).for_each(|(c, &r)| *c = r as u64);
    x.to_representation(Representation::StridedCoefficients);
    x
}

/// The slack element whose leading coefficients are `roots`, in NTT form.
pub fn slack_element(roots: &[u16]) -> RingElement {
    let mut x = strided(roots);
    x.to_representation(Representation::IncompleteNTT);
    x
}

/// `slack_element(roots)` as `prepare_i16_witness` narrows it.
pub fn slack_i16(roots: &[u16]) -> Signed16RingElement {
    let mut out = Signed16RingElement([0; DEGREE]);
    centered_i16_from_u64_mod_q(&mut out.0, &strided(roots).v);
    out
}

/// `squares` non-negative roots of `d`, near-balanced: the first `squares − 4` each take
/// `⌊√(r/k)⌋` of the rest `r` over the `k` slots left, the last one of them giving up a unit when
/// that leaves an even rest, and the last four are the representation of the (odd) rest with the
/// least largest root.
#[cfg_attr(not(test), allow(dead_code))]
pub fn sum_of_squares(d: u64, squares: usize) -> Vec<u64> {
    let mut roots = vec![0; squares];
    sums_of_squares(&[d], squares, &mut roots);
    roots
}

const ROOT_BATCH: usize = 16;

fn sums_of_squares(ds: &[u64], squares: usize, roots: &mut [u64]) {
    assert!(squares >= 4, "only four squares cover every integer");
    assert_eq!(roots.len(), ds.len() * squares);
    let mut rests = ds.to_vec();
    for (j, k) in (5..=squares as u64).rev().enumerate() {
        for (g, rest) in rests.iter_mut().enumerate() {
            let mut x = isqrt_ratio(*rest, k);
            if k == 5 && x > 0 && (*rest - x * x) & 1 == 0 {
                x -= 1;
            }
            roots[g * squares + j] = x;
            *rest -= x * x;
        }
    }
    for (roots, &rest) in roots.chunks_exact_mut(squares).zip(&rests) {
        roots[squares - 4..].copy_from_slice(&four_squares(rest));
    }
}

/// `m = a² + b² + c² + e²` with `a ≥ b ≥ c ≥ e` and `a` least; Lagrange puts it at `a ≤ √m`.
fn four_squares(m: u64) -> [u64; 4] {
    let up = |x: u64| {
        let r = isqrt(x);
        r + (r * r < x) as u64
    };
    for a in up(m.div_ceil(4))..=isqrt(m) {
        let r1 = m - a * a;
        for b in (up(r1.div_ceil(3))..=a.min(isqrt(r1))).rev() {
            let r2 = r1 - b * b;
            if !two_squares_may_reach(r2) {
                continue;
            }
            let mut c = b.min(isqrt(r2));
            let mut e = isqrt(r2 - c * c);
            while e <= c {
                match (c * c + e * e).cmp(&r2) {
                    std::cmp::Ordering::Equal => return [a, b, c, e],
                    std::cmp::Ordering::Less => e += 1,
                    std::cmp::Ordering::Greater => c -= 1,
                }
            }
        }
    }
    unreachable!("every integer is a sum of four squares")
}

fn two_squares_may_reach(n: u64) -> bool {
    let odd = n.checked_shr(n.trailing_zeros() & !1).unwrap_or(0);
    odd & 3 != 3 && odd & 7 != 6
}

fn isqrt(x: u64) -> u64 {
    isqrt_ratio(x, 1)
}

fn isqrt_ratio(x: u64, k: u64) -> u64 {
    let below = |r: u64| r as u128 * r as u128 * k as u128 <= x as u128;
    let mut r = (x as f64 / k as f64).sqrt() as u64;
    while !below(r) {
        r -= 1;
    }
    while below(r + 1) {
        r += 1;
    }
    r
}

/// No root of `sum_of_squares(d, squares)` exceeds this for `d ≤ bound`: `√(r/k)` grows by at
/// most `1/(k−1)` a greedy step, so the rest left for the last four is below `(2τ + 1/2)²`,
/// `τ = √(bound/squares) + Σ_{4≤j<squares} 1/j`.
pub fn root_bound(bound: u64, squares: usize) -> u64 {
    let tau = (bound as f64 / squares as f64).sqrt() + (4..squares).map(|j| 1.0 / j as f64).sum::<f64>();
    (2.0 * tau + 0.5).ceil() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use rokoko::common::sampling::sample_random_short_vector;
    use rokoko::hexl::bindings::{add_mod, multiply_mod};
    use rokoko::protocol::project_coarse::prepare_i16_witness;
    use rokoko::protocol::snark::{prove_claims, table, verify_claims, WitnessBuilder};
    use rokoko::common::matrix::VerticallyAlignedMatrix;

    const SQUARES: usize = 16;

    fn splitmix(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }

    fn centered(c: i64) -> u64 {
        if c < 0 { MOD_Q - c.unsigned_abs() } else { c as u64 }
    }

    fn coefficients(x: &RingElement) -> [u64; DEGREE] {
        let mut c = x.clone();
        c.to_representation(Representation::Coefficients);
        c.v
    }

    fn centered_sq(xs: &[RingElement]) -> u64 {
        xs.iter().flat_map(coefficients).map(|v| v.min(MOD_Q - v).pow(2)).sum()
    }

    fn adversarial(bound: u64, squares: u64) -> Vec<u64> {
        let t = (bound / squares).isqrt();
        let mut ds: Vec<u64> = (0..32).chain([bound, bound - 1, bound / 2, bound / 3]).collect();
        ds.extend((0..32).flat_map(|j| [1 << j, 2 << (2 * j), (1 << (2 * j)) - 1]));
        ds.extend((1..200).map(|k| bound.saturating_sub(k * k)));
        ds.extend((0..64).flat_map(|k| [squares * (t - k).pow(2), squares * (t - k).pow(2) + 2 * k + 1]));
        ds.retain(|&d| d <= bound);
        ds
    }

    #[test]
    fn isqrt_is_the_floor_square_root() {
        let mut st = 0x1500;
        let edges = (0..64).flat_map(|b| [1u64 << b, (1u64 << b) - 1, (1u64 << b) + 1]);
        let squares = (1..=u32::MAX as u64).step_by(65_537).flat_map(|r| [r * r - 1, r * r, r * r + 1]);
        let random = (0..10_000).map(|_| splitmix(&mut st) >> (splitmix(&mut st) % 64));
        for x in edges.chain(squares).chain(random).chain([0, u64::MAX]) {
            assert_eq!(isqrt(x), x.isqrt(), "{x}");
            for k in [3, 5, 127, 128] {
                assert_eq!(isqrt_ratio(x, k), (x / k).isqrt(), "{x} / {k}");
            }
        }
        for n in 0u64..1 << 14 {
            let reached = (0..=n.isqrt()).any(|c| (n - c * c).isqrt().pow(2) == n - c * c);
            assert!(two_squares_may_reach(n) || !reached, "{n} is a sum of two squares");
        }
    }

    #[test]
    fn batched_roots_are_the_single_ones() {
        let cfg = crate::config::Config::data_50();
        let (cap, squares) = (cfg.norm_cap(), cfg.norm_squares);
        let mut st = 0xB47C;
        let ds: Vec<u64> = (0..100).map(|i| if i < 4 { [0, 1, cap, cap - 1][i] } else { splitmix(&mut st) % (cap + 1) }).collect();
        let mut batched = vec![0; ds.len() * squares];
        sums_of_squares(&ds, squares, &mut batched);
        for (d, roots) in ds.iter().zip(batched.chunks_exact(squares)) {
            assert_eq!(roots, reference_sum_of_squares(*d, squares), "{d}");
            assert_eq!(roots.iter().map(|r| r * r).sum::<u64>(), *d);
        }
    }

    fn reference_sum_of_squares(d: u64, squares: usize) -> Vec<u64> {
        let mut roots = Vec::with_capacity(squares);
        let mut rest = d;
        for k in (5..=squares as u64).rev() {
            let mut x = (rest / k).isqrt();
            if k == 5 && x > 0 && (rest - x * x) & 1 == 0 {
                x -= 1;
            }
            roots.push(x);
            rest -= x * x;
        }
        let m = rest;
        let up = |x: u64| x.isqrt() + (x.isqrt().pow(2) < x) as u64;
        for a in up(m.div_ceil(4))..=m.isqrt() {
            let r1 = m - a * a;
            for b in (up(r1.div_ceil(3))..=a.min(r1.isqrt())).rev() {
                let r2 = r1 - b * b;
                let mut c = b.min(r2.isqrt());
                let mut e = (r2 - c * c).isqrt();
                while e <= c {
                    match (c * c + e * e).cmp(&r2) {
                        std::cmp::Ordering::Equal => {
                            roots.extend([a, b, c, e]);
                            return roots;
                        }
                        std::cmp::Ordering::Less => e += 1,
                        std::cmp::Ordering::Greater => c -= 1,
                    }
                }
            }
        }
        unreachable!()
    }

    #[test]
    fn sums_of_squares_are_exact_bounded_and_near_balanced() {
        let mut st = 0x5EED;
        for (bound, squares, excess) in [(1u64 << 26, SQUARES, 64), (1 << 27, SQUARES, 64), (1 << 24, 128, 32), (1 << 20, 4, 1 << 10)] {
            let mut ds = adversarial(bound, squares as u64);
            ds.extend((0..2000).map(|_| splitmix(&mut st) % (bound + 1)));
            let limit = root_bound(bound, squares);
            for d in ds {
                let roots = sum_of_squares(d, squares);
                assert_eq!(roots.len(), squares);
                assert_eq!(roots.iter().map(|x| x * x).sum::<u64>(), d, "d = {d}");
                let max = *roots.iter().max().unwrap();
                assert!(max <= limit, "d = {d}: root {max} over the bound {limit}");
                let balanced = (d.div_ceil(squares as u64) as f64).sqrt().ceil() as u64;
                assert!(max <= balanced + excess, "d = {d}: root {max}, balanced {balanced}");
            }
        }
        assert_eq!(sum_of_squares(0, SQUARES), vec![0; SQUARES]);
    }

    #[test]
    fn the_root_bound_holds_at_its_limit_and_fits_i16_at_our_bounds() {
        assert!(root_bound(1 << 27, SQUARES) <= 2 * 2897 + 4);
        assert!(root_bound(1 << 27, SQUARES) < 1 << 13);
        assert_eq!(root_bound(1 << 20, 4), 2 * 512 + 1);
        for d in [(1u64 << 26) - 1, 1 << 26, 3 << 24] {
            assert!(sum_of_squares(d, SQUARES).into_iter().max().unwrap() <= root_bound(1 << 26, SQUARES));
        }
    }

    #[test]
    #[should_panic(expected = "overflow i16")]
    fn roots_past_i16_are_refused() {
        let n = 1usize << 12;
        GroupNorm::new(Region::new(0, 8, n), 1, 1 << 34, Region::new(8, 4, n), SQUARES, 3);
    }

    #[test]
    #[should_panic(expected = "slack root overflows u16")]
    fn a_root_past_u16_panics() {
        let n = 1usize << 12;
        let norms = GroupNorm { data: Region::new(0, 8, n), group_log: 1, target: 1 << 40, slack: Region::new(8, 4, n), squares: SQUARES, reps: 3 };
        norms.roots(&[0; 4]);
    }

    #[test]
    #[should_panic(expected = "slack root overflows i16")]
    fn a_root_past_i16_panics() {
        slack_i16(&[1 << 15]);
    }

    #[test]
    fn a_field_table_entry_scales_every_coefficient() {
        rokoko::common::init_common();
        let data = sample_random_short_vector(8, 1 << 20, Representation::IncompleteNTT);
        let mut layout = WitnessBuilder::new(8, 2);
        let at = layout.push(&data);
        let w = layout.finish();
        let gamma: Vec<u64> = (0..8).map(|i| MOD_Q - 12345 - 7 * i).collect();
        let got = coefficients(&(table(gamma.clone()).on(at.vars()) * witness_in(at)).sum(&w));
        let mut want = [0u64; DEGREE];
        for (x, &g) in data.iter().zip(&gamma) {
            for (acc, c) in want.iter_mut().zip(coefficients(x)) {
                *acc = unsafe { add_mod(*acc, multiply_mod(c, g, MOD_Q), MOD_Q) };
            }
        }
        assert_eq!(got, want);
    }

    /// `2^6` groups of `2^3` elements, group `g` at coefficients up to `32 >> g % 6`, exactly that
    /// for even `g`; the target is every coefficient at `64`.
    struct Setup {
        norms: GroupNorm,
        witness: VerticallyAlignedMatrix<RingElement>,
    }

    fn setup(seed: u64) -> Setup {
        rokoko::common::init_common();
        let (groups, group_log, n) = (64, 3, 1 << 12);
        let target = (DEGREE << group_log) as u64 * 64 * 64;
        let mut st = seed;
        let data: Vec<RingElement> = (0..groups << group_log)
            .map(|i| {
                let g = i >> group_log;
                let s = 32i64 >> (g % 6);
                let mut x = RingElement::zero(Representation::Coefficients);
                for c in x.v.iter_mut() {
                    let r = splitmix(&mut st);
                    *c = centered(if g % 2 == 0 { s * (2 * (r & 1) as i64 - 1) } else { (r % (2 * s as u64)) as i64 - s });
                }
                x.to_representation(Representation::IncompleteNTT);
                x
            })
            .collect();
        let mut layout = WitnessBuilder::new(n / 8, 8);
        let data_at = layout.push(&data);
        let slack_at = layout.push(&vec![RingElement::zero(Representation::IncompleteNTT); groups]);
        let witness = layout.finish();
        let norms = GroupNorm::new(data_at, group_log, target, slack_at, SQUARES, 3);
        let mut s = Setup { norms, witness };
        top_up(&mut s);
        s
    }

    /// The slack of `s.norms` in every group.
    fn top_up(s: &mut Setup) {
        let norms = s.norms;
        let roots = norms.roots(&norms.norms(&s.witness.data[norms.data().range()]));
        for (x, roots) in s.witness.data[norms.slack().range()].iter_mut().zip(roots.chunks(SQUARES)) {
            *x = slack_element(roots);
        }
    }

    fn prefixed() -> Transcript {
        let mut hw = Transcript::new();
        hw.update_with_u64(0xC0FFEE);
        hw
    }

    /// Proves with `s.norms`, verifies with `verifier`.
    fn roundtrip(s: &Setup, verifier: &GroupNorm, tamper: impl Fn(&mut Vec<RingElement>)) {
        let (norms, w) = (&s.norms, &s.witness);
        let mut hw = prefixed();
        let draw = norms.draw(&mut hw);
        let mut values = norms.values(&w.data, &draw);
        let claim = norms.claim(&draw, &values, &mut hw);
        let (proof, _) = prove_claims(w, &[claim], &mut hw);
        tamper(&mut values);
        let mut hv = prefixed();
        let draw = verifier.draw(&mut hv);
        let claim = verifier.claim(&draw, &values, &mut hv);
        verify_claims(w, &[claim], &proof, &mut hv);
        assert_eq!(hw.sample_u64(), hv.sample_u64(), "transcripts diverged");
        draw.check(&values);
    }

    #[test]
    fn the_slack_tops_every_group_up_to_the_target() {
        let s = setup(0x51);
        let (norms, w) = (&s.norms, &s.witness);
        let data = &w.data[norms.data().range()];
        let want: Vec<u64> = data.chunks(norms.group_len()).map(centered_sq).collect();
        assert_eq!(norms.norms(data), want);
        let i16s = prepare_i16_witness(w);
        assert_eq!(norms.norms_i16(&i16s.data[norms.data().range()]), want);
        assert_eq!(norms.target, (DEGREE << 3) as u64 * 64 * 64);
        assert_eq!(want.iter().max(), Some(&((DEGREE << 3) as u64 * 32 * 32)));
        let roots = norms.roots(&want);
        for (g, x) in w.data[norms.slack().range()].iter().enumerate() {
            let c = coefficients(x);
            assert!(c[SQUARES..].iter().all(|&v| v == 0));
            assert_eq!(want[g] + centered_sq(std::slice::from_ref(x)), norms.target, "group {g}");
            assert_eq!(slack_i16(&roots[g * SQUARES..][..SQUARES]).0, i16s.data[norms.slack().start() + g].0, "group {g}");
        }
        assert!(want.iter().any(|&n| n < norms.target / 64));
    }

    #[test]
    fn the_values_are_the_claim_sums_and_honest_claims_roundtrip() {
        let s = setup(0x52);
        let (norms, w) = (&s.norms, &s.witness);
        let draw = norms.draw(&mut prefixed());
        let values = norms.values(&w.data, &draw);
        for (rho, t) in draw.points.iter().zip(&values) {
            let squared = |r: Region| witness_in(r) * witness_in(r).conjugate();
            let group = norms.data().vars().leading(norms.data().vars().len() - norms.group_log as usize);
            let expr = eq(&rho[..]).on(group) * squared(norms.data()) + eq(&rho[..]).on(norms.slack().vars()) * squared(norms.slack());
            assert_eq!(&expr.sum(w), t);
        }
        roundtrip(&s, norms, |_| {});
    }

    #[test]
    #[should_panic(expected = "round claim mismatch")]
    fn a_tampered_value_is_rejected_by_the_claim() {
        let s = setup(0x53);
        roundtrip(&s, &s.norms, |v| v[1] += &RingElement::constant(1, Representation::IncompleteNTT));
    }

    #[test]
    #[should_panic(expected = "group norm repetition 0")]
    fn a_tampered_constant_term_is_rejected_by_the_check() {
        let s = setup(0x54);
        let mut values = s.norms.values(&s.witness.data, &s.norms.draw(&mut prefixed()));
        values[0] += &RingElement::constant(1, Representation::IncompleteNTT);
        s.norms.draw(&mut prefixed()).check(&values);
    }

    #[test]
    #[should_panic(expected = "group norm repetition 0")]
    fn a_proof_built_with_a_larger_target_is_rejected() {
        let mut s = setup(0x57);
        let n = s.norms;
        s.norms = GroupNorm::new(n.data(), n.group_log, n.target + 1, n.slack(), SQUARES, 3);
        top_up(&mut s);
        roundtrip(&s, &n, |_| {});
    }

    #[test]
    #[should_panic(expected = "group 7 has norm² 4194305 over the target 4194304")]
    fn roots_are_refused_over_the_target() {
        let s = setup(0x5A);
        let mut norms = vec![0; 64];
        norms[7] = s.norms.target + 1;
        s.norms.roots(&norms);
    }

    #[test]
    #[should_panic(expected = "group norm repetition 0")]
    fn slack_moved_between_groups_is_rejected() {
        let mut s = setup(0x55);
        let at = s.norms.slack().start();
        s.witness.data.swap(at + 3, at + 40);
        roundtrip(&s, &s.norms, |_| {});
    }

    #[test]
    #[should_panic(expected = "group norm repetition 0")]
    fn a_group_over_the_target_is_rejected_even_when_the_total_is_right() {
        let mut s = setup(0x56);
        let (data, slack, len, target) = (s.norms.data(), s.norms.slack(), s.norms.group_len(), s.norms.target);
        let norms = s.norms.norms(&s.witness.data[data.range()]);
        let over = 5;
        let first = &mut s.witness.data[data.start() + over * len];
        let mut c = coefficients(first);
        let old = c[0].min(MOD_Q - c[0]);
        c[0] = (old * old + target - norms[over] + 1).isqrt() + 1;
        *first = RingElement { v: c, representation: Representation::Coefficients };
        first.to_representation(Representation::IncompleteNTT);
        let excess = norms[over] - old * old + c[0] * c[0] - target;
        let under = (0..norms.len()).filter(|&g| g != over).max_by_key(|&g| target - norms[g]).unwrap();
        let roots: Vec<u16> = sum_of_squares(target - norms[under] - excess, SQUARES).into_iter().map(|r| u16::try_from(r).unwrap()).collect();
        s.witness.data[slack.start() + over] = RingElement::zero(Representation::IncompleteNTT);
        s.witness.data[slack.start() + under] = slack_element(&roots);
        let w = &s.witness.data;
        assert!(s.norms.norms(&w[data.range()])[over] > target);
        assert_eq!(centered_sq(&w[data.range()]) + centered_sq(&w[slack.range()]), target * slack.len() as u64);
        roundtrip(&s, &s.norms, |_| {});
    }
}
