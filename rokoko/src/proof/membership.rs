//! RS membership of every data row, read through the leaf layer.
//!
//! The transcript draws `ρ ∈ F_{q^4}` and `β ∈ F_{q^4}^{log(rows/DEGREE)}`: `h = fold(ρ)` is a random
//! dual codeword over the columns, `2^{d·base_log}` recomposes the digits and `eq(β, ·)` batches the
//! blocks. Zero on codewords; a non-codeword passes w.p. `≤ (L−M−1 + log(rows/DEGREE))/q^4`.

use incomplete_rexl::pow_mod;
use rokoko::common::hash::HashWrapper;
use rokoko::common::ring_arithmetic::{Representation, RingElement};
use rokoko::protocol::snark::{challenge_point, combination, eq, table, witness_in, Claim, Region};

use crate::config::Config;
use crate::encode::weights::WeightCtx;

pub fn membership_claim(cfg: &Config, weights: &WeightCtx, leaves_at: Region, hw: &mut HashWrapper) -> Claim {
    let vars = leaves_at.vars();
    let (col, within) = vars.split_at(vars.len() - cfg.blocks().ilog2() as usize);
    let (digit, block) = within.split_at(cfg.k.ilog2() as usize);
    assert_eq!(1 << col.len(), weights.len(), "leaf columns do not match the code length");
    let rho = challenge_point(hw, 1)[0];
    let beta = challenge_point(hw, block.len());
    let factors = vec![table(weights.fold(&rho)).on(col), table(digit_weights(cfg)).on(digit), eq(beta).on(block)];
    let one = RingElement::constant(1, Representation::IncompleteNTT);
    Claim::sums_to_zero(combination(vec![(one, factors)]).on(vars) * witness_in(leaves_at))
}

/// `2^{d·base_log}` for every digit `d`.
fn digit_weights(cfg: &Config) -> Vec<u64> {
    (0..cfg.k as u64).map(|d| pow_mod(1 << cfg.base_log, d, cfg.q)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::ring_encode::RingLift;
    use crate::encode::rs_encode::RsCode;
    use crate::proof::layout::place_witness;
    use crate::proof::tests::{instance, prefixed, small, TINY};
    use crate::sampler::sample_data;
    use rokoko::common::config::DEGREE;
    use rokoko::common::ring_arithmetic::FieldExtension;
    use rokoko::protocol::snark::{embed_fe, prove_claims, tensor_at, verify_claims};

    fn leaves(cfg: &Config, cw: &[u64]) -> Vec<RingElement> {
        RingLift::new(cfg).lift_to_witness(cw).data
    }

    fn codeword(cfg: &Config, seed: u64) -> Vec<u64> {
        RsCode::new(cfg).encode_table(&sample_data(cfg, seed), cfg.rows)
    }

    fn naive_t(cfg: &Config, leaves: &[RingElement], h: &[FieldExtension], beta: &[FieldExtension]) -> RingElement {
        let (q, per) = (cfg.q as u128, cfg.rows / DEGREE);
        let mut t = RingElement::zero(Representation::IncompleteNTT);
        for (j, column) in leaves.chunks(cfg.blocks()).enumerate() {
            for (i, w) in column.iter().enumerate() {
                let (d, b) = (i / per, i % per);
                let g = FieldExtension::from_base(((1u128 << (cfg.base_log as usize * d)) % q) as u64);
                let mut x = w.clone();
                x *= &embed_fe(&(h[j] * g * tensor_at(beta, b)));
                t += &x;
            }
        }
        t
    }

    #[test]
    fn honest_rows_sum_to_zero() {
        rokoko::common::init_common();
        let cfg = small(5);
        let lv = leaves(&cfg, &codeword(&cfg, 0xA2));
        let (weights, vars) = (WeightCtx::new(&cfg), (cfg.rows / DEGREE).ilog2() as usize);
        let mut hw = prefixed();
        let base = (FieldExtension::from_base(cfg.q - 1), vec![FieldExtension::from_base(1); vars]);
        for (rho, beta) in [(challenge_point(&mut hw, 1)[0], challenge_point(&mut hw, vars)), base] {
            assert_eq!(naive_t(&cfg, &lv, &weights.fold(&rho), &beta), RingElement::zero(Representation::IncompleteNTT));
        }
    }

    #[test]
    fn digit_weights_recompose_the_values_of_each_row() {
        rokoko::common::init_common();
        let cfg = small(3);
        let (cw, per) = (codeword(&cfg, 0xA4), cfg.rows / DEGREE);
        let lv = leaves(&cfg, &cw);
        for b in 0..per {
            let mut sum = RingElement::zero(Representation::IncompleteNTT);
            for (d, &g) in digit_weights(&cfg).iter().enumerate() {
                let mut x = lv[d * per + b].clone();
                x *= &RingElement::constant(g, Representation::IncompleteNTT);
                sum += &x;
            }
            sum.to_representation(Representation::Coefficients);
            for r in 0..DEGREE {
                assert_eq!(sum.v[r], cw[(b * DEGREE + r) * cfg.l()], "row {}", b * DEGREE + r);
            }
        }
    }


    #[test]
    fn honest_claim_roundtrips() {
        rokoko::common::init_common();
        let (cfg, _, tree) = instance(3, 0xA5);
        let w = place_witness(&tree, TINY.0, TINY.1);
        let (lv_at, weights) = (w.segments[0], WeightCtx::new(&cfg));
        let mut hw = prefixed();
        let claim = membership_claim(&cfg, &weights, lv_at, &mut hw);
        let (proof, _) = prove_claims(&w.matrix, &[claim], &mut hw);
        let mut hv = prefixed();
        let claim = membership_claim(&cfg, &weights, lv_at, &mut hv);
        verify_claims((w.matrix.height, w.matrix.width), &[claim], &proof, &mut hv);
        assert_eq!(hw.sample_u64(), hv.sample_u64(), "transcripts diverged");
    }
}
