//! `ct(Σ_l Σ w · (conj(w) - conj(1̄)))` over the trace is `Σ_c x_c (x_c - 1)`, a sum of non-negative
//! integers the chain's certified l2 bound keeps below q; zero forces every coefficient into `{0, 1}`.
//! One unrandomised claim covers every layer, since nothing can cancel.

use rokoko::common::ring_arithmetic::{Representation, RingElement};
use rokoko::protocol::snark::{witness_in, Claim, ClaimExpr, Region};

use crate::encode::{num_threads, run_all};

/// `ct(x · ones_conj()) = Σ_c x_c`.
pub fn ones_conj() -> RingElement {
    let mut ones = RingElement::all(1, Representation::Coefficients);
    ones.to_representation(Representation::IncompleteNTT);
    ones.conjugate()
}

fn dyadic(mut from: usize, to: usize, n: usize) -> Vec<Region> {
    let mut blocks = Vec::new();
    while from < to {
        let len = 1 << (to - from).ilog2().min(from.trailing_zeros());
        blocks.push(Region::new(from, len, n));
        from += len;
    }
    blocks
}

/// Everything after the leaves but the slack, in aligned blocks.
pub fn trace_regions(leaves: Region, slack: Region, n: usize) -> Vec<Region> {
    assert_eq!(leaves.start(), 0, "the leaves must lead the witness");
    assert!(leaves.len() <= slack.start(), "the slack must follow the leaves");
    [dyadic(leaves.len(), slack.start(), n), dyadic(slack.range().end, n, n)].concat()
}

/// `Σ x · f(x)`, where `f(x, out)` writes the right factor of each term.
pub fn sum_parallel(data: &[RingElement], f: impl Fn(&RingElement, &mut RingElement) + Sync) -> RingElement {
    let zero = || RingElement::zero(Representation::IncompleteNTT);
    let chunk = data.len().div_ceil(num_threads()).max(1);
    let f = &f;
    run_all(data.chunks(chunk).map(|band| {
        move || {
            let (mut acc, mut right, mut prod) = (zero(), zero(), zero());
            for x in band {
                f(x, &mut right);
                prod *= (x, &right);
                acc += &prod;
            }
            acc
        }
    }))
    .into_iter()
    .fold(zero(), |mut t, p| {
        t += &p;
        t
    })
}

pub fn binariness_value(data: &[RingElement], trace: &[Region]) -> RingElement {
    let oc = ones_conj();
    trace.iter().fold(RingElement::zero(Representation::IncompleteNTT), |mut total, r| {
        total += &sum_parallel(&data[r.range()], |w, right| {
            w.conjugate_into(right);
            *right -= &oc;
        });
        total
    })
}

fn binariness_expr(trace: &[Region]) -> ClaimExpr {
    let oc = ones_conj();
    trace
        .iter()
        .map(|&r| witness_in(r) * witness_in(r).conjugate() - witness_in(r).scale(&oc))
        .reduce(|a, b| a + b)
        .expect("the trace has at least one layer")
}

pub fn binariness_claim(trace: &[Region], value: RingElement) -> Claim {
    Claim::sums_to(binariness_expr(trace), value)
}

pub fn check_binariness(value: &RingElement) {
    let mut c = value.clone();
    c.to_representation(Representation::Coefficients);
    let residue = c.v[0];
    assert_eq!(residue, 0, "binariness residue {residue} is nonzero");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proof::layout::place_witness;
    use crate::proof::norm::leaf_norms;
    use crate::proof::tests::{flip_bit, instance, set_coefficient, TINY};
    use rokoko::common::config::{DEGREE, MOD_Q as Q};
    use rokoko::common::matrix::VerticallyAlignedMatrix;
    use rokoko::protocol::snark::WitnessBuilder;

    fn ct(x: &RingElement) -> u64 {
        let mut c = x.clone();
        c.to_representation(Representation::Coefficients);
        c.v[0]
    }

    fn claim_ct(w: &VerticallyAlignedMatrix<RingElement>, r: Region, scale: &RingElement) -> u64 {
        ct(&(witness_in(r) * witness_in(r).conjugate() - witness_in(r).scale(scale)).sum(w))
    }

    fn trace_of(cfg: &crate::config::Config, tree: &crate::tree::Tree) -> Vec<Region> {
        let n = TINY.0 * TINY.1;
        trace_regions(tree.segments()[0], leaf_norms(&tree.shape(), cfg.l(), n).slack(), n)
    }

    // `x_127 = 2` alone: `x(x-1) = 2` the right way round, `x² + x = 6` with `ones` unconjugated.
    #[test]
    fn ones_conj_has_the_orientation_that_gives_x_times_x_minus_one() {
        rokoko::common::init_common();
        let mut data = vec![RingElement::zero(Representation::IncompleteNTT); 8];
        set_coefficient(&mut data[0], DEGREE - 1, 2);
        let mut layout = WitnessBuilder::new(8, 8);
        let r = layout.push(&data);
        let w = layout.finish();
        let mut ones = RingElement::all(1, Representation::Coefficients);
        ones.to_representation(Representation::IncompleteNTT);
        assert_eq!(claim_ct(&w, r, &ones_conj()), 2);
        assert_eq!(claim_ct(&w, r, &ones), 6);
    }

    #[test]
    fn trace_regions_tile_everything_after_the_leaves_but_the_slack() {
        let n = 1 << 12;
        for (leaves, slack) in [(1 << 8, (1 << 8, 1 << 4)), (1 << 8, (3 << 9, 1 << 5)), (1 << 10, ((1 << 12) - 8, 8)), (1 << 6, (1 << 11, 1 << 11))] {
            let slack = Region::new(slack.0, slack.1, n);
            let regions = trace_regions(Region::new(0, leaves, n), slack, n);
            let mut covered = vec![0u8; n];
            for r in regions.iter().chain([&slack]) {
                covered[r.range()].iter_mut().for_each(|c| *c += 1);
            }
            assert!(covered[..leaves].iter().all(|&c| c == 0) && covered[leaves..].iter().all(|&c| c == 1));
            assert!(regions.len() <= 2 * n.ilog2() as usize);
        }
    }

    #[test]
    fn honest_trace_value_is_the_claim_sum_and_zero() {
        rokoko::common::init_common();
        let (cfg, _, tree) = instance(3, 0xC1);
        let w = place_witness(&tree, TINY.0, TINY.1);
        let trace = trace_of(&cfg, &tree);
        let value = binariness_value(&w.matrix.data, &trace);
        assert_eq!(value, binariness_expr(&trace).sum(&w.matrix));
        check_binariness(&value);
    }

    #[test]
    #[should_panic(expected = "binariness residue 2 is nonzero")]
    fn a_digit_of_two_trips_the_check() {
        rokoko::common::init_common();
        let (cfg, _, tree) = instance(3, 0xC2);
        let mut w = place_witness(&tree, TINY.0, TINY.1);
        set_coefficient(&mut w.matrix.data[w.segments[2].start() + 11], 0, 2);
        check_binariness(&binariness_value(&w.matrix.data, &trace_of(&cfg, &tree)));
    }

    #[test]
    fn a_flipped_bit_stays_binary() {
        rokoko::common::init_common();
        let (cfg, _, tree) = instance(3, 0xC3);
        let mut w = place_witness(&tree, TINY.0, TINY.1);
        flip_bit(&mut w.matrix.data[w.segments[1].start() + 3], 17);
        check_binariness(&binariness_value(&w.matrix.data, &trace_of(&cfg, &tree)));
    }

    // Every trace coefficient at `|x| ≤ 2^7` still sums below q: far above what the l2 bound admits.
    #[test]
    fn the_coarse_bound_cannot_wrap() {
        let cfg = crate::config::Config::data_200();
        let n = crate::proof::instantiation::witness_len(&cfg);
        let b = 1u64 << 7;
        assert!(((n - cfg.blocks() * cfg.l()) * DEGREE) as u64 * (b * b + b) < Q / 32);
    }
}
