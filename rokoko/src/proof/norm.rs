//! The leaf layer as [`GroupNorm`] data, in groups of `2^group_log` columns.

use rokoko::protocol::snark::Region;

use super::layout::slack_segment;
use crate::group_norm::GroupNorm;
use crate::tree::Shape;

pub fn leaf_norms(shape: &Shape, leaf_nodes: usize, n: usize) -> GroupNorm {
    let leaves = Region::new(0, leaf_nodes * shape.blocks, n);
    let group_log = shape.group_log + shape.blocks.ilog2();
    let slack = slack_segment(shape, leaf_nodes, n);
    GroupNorm::new(leaves, group_log, shape.norm_cap, slack, shape.norm_squares, shape.norm_reps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::group_norm::root_bound;
    use crate::proof::tests::{instance, TINY};
    use rokoko::common::config::{DEGREE, MOD_Q as Q};
    use rokoko::common::ring_arithmetic::{Representation, RingElement};

    fn centered_sq(data: &[RingElement]) -> u64 {
        data.iter()
            .map(|x| {
                let mut c = x.clone();
                c.to_representation(Representation::Coefficients);
                c.v.iter().map(|&v| v.min(Q - v).pow(2)).sum::<u64>()
            })
            .sum()
    }

    #[test]
    fn every_leaf_group_and_its_slack_sum_to_the_cap() {
        rokoko::common::init_common();
        let (cfg, _, tree) = instance(3, 0xB1);
        let norms = leaf_norms(&tree.shape(), cfg.l(), TINY.0 * TINY.1);
        let (w, len) = (tree.witness(), cfg.blocks());
        assert_eq!(norms.data(), tree.segments()[0]);
        assert_eq!(norms.group_len(), len);
        let energies: Vec<u64> = w[norms.data().range()].chunks(len).map(centered_sq).collect();
        for (g, &e) in energies.iter().enumerate() {
            let slack = &w[norms.slack().start() + g..][..1];
            assert_eq!(e + centered_sq(slack), cfg.norm_cap(), "group {g}");
        }
    }

    #[test]
    fn the_presets_keep_the_bound_far_below_q_and_the_roots_below_2_to_the_13() {
        for cfg in [Config::data_12(), Config::data_50(), Config::data_100(), Config::data_200()] {
            let b = cfg.group_bound();
            assert_eq!(b, (cfg.blocks() * DEGREE) as u64 * 64 * 64);
            assert_eq!(cfg.norm_cap(), b / 3);
            assert!(b < Q >> 19);
            assert!(root_bound(b, cfg.norm_squares) < 1 << 13);
        }
    }
}
