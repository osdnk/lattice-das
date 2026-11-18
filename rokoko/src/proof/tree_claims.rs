//! One claim per committed layer: `eq(α)` over the parent index batches every node equation
//! "row · children = recomposed planes of the parent", so the claim count is the depth, not the
//! node count. The top layer hashes to the root, the only public value in the batch.

use rokoko::common::config::MOD_Q as Q;
use rokoko::common::hash::HashWrapper;
use rokoko::common::ring_arithmetic::RingElement;
use rokoko::protocol::snark::{challenge_point, eq, eq_weighted_sum, powers, table, witness_in, Claim, Region};

use crate::tree::digits::offset_element;
use crate::tree::matrices::AjtaiMatrices;

pub fn tree_claims(m: &AjtaiMatrices, root: &RingElement, segments: &[Region], hw: &mut HashWrapper) -> Vec<Claim> {
    let depth = segments.len();
    (0..depth)
        .map(|l| {
            if l == 0 {
                return rank_two_leaf_claim(m, segments[0], segments[1], hw);
            }
            let (layer, row) = (segments[l], m.at(l + 1).row(0));
            let (parent, block) = layer.vars().split_at(layer.vars().len() - row.len().ilog2() as usize);
            let hash = table(row).on(block) * witness_in(layer);
            if l + 1 == depth {
                assert!(parent.is_empty(), "the top layer must hash to the root alone");
                return Claim::sums_to(hash, root.clone());
            }
            let next = segments[l + 1];
            let alpha = challenge_point(hw, parent.len());
            let (parent_next, digit) = next.vars().split_at(parent.len());
            let expr = eq(&alpha).on(parent) * hash
                - eq(&alpha).on(parent_next) * powers(2, digit.len()).on(digit) * witness_in(next);
            match m.shape.digits_at(l + 1).offset {
                0 => Claim::sums_to_zero(expr),
                offset => Claim::sums_to(expr, offset_element(Q - offset)),
            }
        })
        .collect()
}

/// `A0` has two rows; `ρ` folds them into one table, and `[α, ρ]` addresses the digest row.
fn rank_two_leaf_claim(m: &AjtaiMatrices, leaves: Region, next: Region, hw: &mut HashWrapper) -> Claim {
    let (col, block) = leaves.vars().split_at(leaves.vars().len() - m.shape.blocks.ilog2() as usize);
    let alpha = challenge_point(hw, col.len());
    let rho = challenge_point(hw, 1);
    let folded: Vec<RingElement> = m
        .a0
        .row(0)
        .iter()
        .zip(m.a0.row(1))
        .map(|(a, b)| eq_weighted_sum(&rho, &[a.clone(), b.clone()]))
        .collect();
    let (node_row, digit) = next.vars().split_at(col.len() + 1);
    let lhs = eq(&alpha).on(col) * table(folded).on(block) * witness_in(leaves);
    let rhs = eq([alpha, rho].concat()).on(node_row) * powers(2, digit.len()).on(digit) * witness_in(next);
    Claim::sums_to_zero(lhs - rhs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proof::layout::{place_witness, Witness};
    use crate::proof::tests::{bump, flip_bit, instance, prefixed, TINY};
    use rokoko::protocol::snark::{prove_claims, verify_claims};

    fn roundtrip(m: &AjtaiMatrices, w: &Witness, root: &RingElement) {
        let mut hw = prefixed();
        let claims = tree_claims(m, root, &w.segments, &mut hw);
        let (proof, _) = prove_claims(&w.matrix, &claims, &mut hw);
        let mut hv = prefixed();
        let claims = tree_claims(m, root, &w.segments, &mut hv);
        verify_claims((w.matrix.height, w.matrix.width), &claims, &proof, &mut hv);
        assert_eq!(hw.sample_u64(), hv.sample_u64(), "transcripts diverged");
    }

    #[test]
    fn honest_claims_hold_and_count_the_layers() {
        rokoko::common::init_common();
        let (_, m, tree) = instance(3, 0x7EE);
        let w = place_witness(&tree, TINY.0, TINY.1);
        let claims = tree_claims(&m, tree.root(), &w.segments, &mut prefixed());
        assert_eq!(claims.len(), 5);
        roundtrip(&m, &w, tree.root());
    }

    #[test]
    #[should_panic(expected = "round claim mismatch")]
    fn a_nudged_leaf_is_rejected() {
        rokoko::common::init_common();
        let (_, m, tree) = instance(3, 0x7EE);
        let mut w = place_witness(&tree, TINY.0, TINY.1);
        bump(&mut w.matrix.data[w.segments[0].start() + 7]);
        roundtrip(&m, &w, tree.root());
    }

    #[test]
    #[should_panic(expected = "round claim mismatch")]
    fn flipped_trace_bit_is_rejected() {
        rokoko::common::init_common();
        let (_, m, tree) = instance(3, 0x7EE);
        let mut w = place_witness(&tree, TINY.0, TINY.1);
        flip_bit(&mut w.matrix.data[w.segments[3].start() + 5], 9);
        roundtrip(&m, &w, tree.root());
    }

    #[test]
    #[should_panic(expected = "round claim mismatch")]
    fn flipped_second_digest_row_is_rejected() {
        rokoko::common::init_common();
        let (cfg, m, tree) = instance(3, 0x7EE);
        let mut w = place_witness(&tree, TINY.0, TINY.1);
        flip_bit(&mut w.matrix.data[w.segments[1].start() + cfg.a0_digits().stride + 5], 0);
        roundtrip(&m, &w, tree.root());
    }

    #[test]
    #[should_panic(expected = "round claim mismatch")]
    fn wrong_root_is_rejected() {
        rokoko::common::init_common();
        let (_, m, tree) = instance(3, 0x7EE);
        let w = place_witness(&tree, TINY.0, TINY.1);
        let mut root = tree.root().clone();
        bump(&mut root);
        roundtrip(&m, &w, &root);
    }
}
