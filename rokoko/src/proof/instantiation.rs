//! The rokoko chains, built from the library's `Aux*` types: `2^14 × 2^8` for data_50 and data_100,
//! `2^15 × 2^8` for data_200. Levels 0-1 are exact-norm with a coarse random projection of the
//! committed witness; every level opens twice, because the group-norm and binariness claims conjugate.

use rokoko::protocol::config::{Config as Chain, SimpleConfig, SumcheckConfig};
use rokoko::protocol::config_generator::{AuxConfig, AuxProjection, AuxRecursionConfig, AuxSumcheckConfig};
use rokoko::protocol::params::assign_norm_bounds;

use super::layout::extent;
use crate::config::Config;
use crate::tree::Shape;

pub const OPENINGS: usize = 2;

/// `(base_log, chunks, rank)` of a recursion level.
type Rec = (usize, usize, usize);

enum Proj {
    Coarse(Rec),
    Fine { constant_term: Rec, batched: Rec },
}

struct Level {
    exact: bool,
    height_log: u32,
    width_log: u32,
    ratio_log: u32,
    rank: usize,
    commitment: Rec,
    opening: Rec,
    projection: Proj,
    /// `(chunks, base_log)` of the folded witness.
    folded: (usize, usize),
    /// Where every recursion of the level ends; the last sumcheck level stops at its first.
    tail: Option<Rec>,
}

const TAIL: Rec = (5, 11, 1);

struct Instantiation {
    levels: [Level; 7],
    last: SimpleConfig,
    /// Measured by one `calibration` run; `assign_norm_bounds` adds rokoko's `NORM_MARGIN`.
    nb: [[f64; 3]; 8],
}

const fn last(rank: usize) -> SimpleConfig {
    SimpleConfig {
        witness_height: 1 << 8,
        witness_width: 1 << 2,
        projection_ratio: 1 << 7,
        projection_height: 1 << 8,
        basic_commitment_rank: rank,
        witness_norm_bound: f64::INFINITY,
        projection_norm_bound: f64::INFINITY,
    }
}

/// Every commitment clears 128 bits in rokoko's estimator at its rank, and the digits follow rokoko's
/// own chains for `rings/n128_d4.toml`: level 4's base-`2^10` constant term would overflow level 5's
/// base-`2^7` fold window, and level 6 at rank 5 fits its `2^10` composed witness only with these digits.
#[rustfmt::skip]
const MEDIUM: Instantiation = Instantiation {
    levels: [
        Level { exact: true,  height_log: 14, width_log: 8, ratio_log: 5, rank: 8, commitment: (7, 8, 4), opening: (7, 8, 4), projection: Proj::Coarse((8, 2, 4)), folded: (4, 4), tail: Some(TAIL) },
        Level { exact: true,  height_log: 15, width_log: 4, ratio_log: 5, rank: 6, commitment: (7, 8, 4), opening: (7, 8, 4), projection: Proj::Coarse((9, 2, 4)), folded: (2, 7), tail: Some(TAIL) },
        Level { exact: false, height_log: 13, width_log: 4, ratio_log: 5, rank: 6, commitment: (7, 8, 2), opening: (7, 8, 2), projection: Proj::Coarse((8, 2, 2)), folded: (2, 7), tail: Some(TAIL) },
        Level { exact: false, height_log: 10, width_log: 5, ratio_log: 5, rank: 6, commitment: (7, 8, 2), opening: (7, 8, 2), projection: Proj::Fine { constant_term: (9, 2, 2), batched: (7, 8, 2) }, folded: (2, 8), tail: Some(TAIL) },
        Level { exact: false, height_log: 8,  width_log: 5, ratio_log: 5, rank: 6, commitment: (7, 8, 2), opening: (7, 8, 2), projection: Proj::Fine { constant_term: (9, 2, 2), batched: (7, 8, 2) }, folded: (2, 8), tail: Some(TAIL) },
        Level { exact: false, height_log: 9,  width_log: 3, ratio_log: 5, rank: 5, commitment: (7, 8, 2), opening: (7, 8, 2), projection: Proj::Fine { constant_term: (9, 2, 2), batched: (7, 8, 2) }, folded: (2, 7), tail: Some(TAIL) },
        Level { exact: false, height_log: 8,  width_log: 3, ratio_log: 6, rank: 5, commitment: (9, 6, 2), opening: (10, 5, 2), projection: Proj::Fine { constant_term: (9, 2, 2), batched: (10, 5, 2) }, folded: (2, 7), tail: None },
    ],
    last: last(4),
    nb: [
        [223934.61597082304, 1142.833758689338, 6846039.899834794],
        [159419.99976790868, 1153.5493054048447, 2541645.8146163877],
        [62781.36103972261, 808.9245947552837, f64::INFINITY],
        [55664.94202817425, 927.9590508206707, f64::INFINITY],
        [33689.841777604124, 943.3652526990805, f64::INFINITY],
        [23178.484160962726, 938.1215273086957, f64::INFINITY],
        [53963.894966912834, 53539.36463948746, f64::INFINITY],
        [300572.6548440493, 630307.9451180986, f64::INFINITY],
    ],
};

/// The root projects at ratio `2^6`, so it composes to `2^19` like MEDIUM's and levels 1+ keep MEDIUM's shapes.
#[rustfmt::skip]
const LARGE: Instantiation = Instantiation {
    levels: [
        Level { exact: true,  height_log: 15, width_log: 8, ratio_log: 6, rank: 8, commitment: (7, 8, 4), opening: (7, 8, 4), projection: Proj::Coarse((8, 2, 4)), folded: (4, 4), tail: Some(TAIL) },
        Level { exact: true,  height_log: 15, width_log: 4, ratio_log: 5, rank: 6, commitment: (7, 8, 4), opening: (7, 8, 4), projection: Proj::Coarse((9, 2, 4)), folded: (2, 7), tail: Some(TAIL) },
        Level { exact: false, height_log: 13, width_log: 4, ratio_log: 5, rank: 6, commitment: (7, 8, 2), opening: (7, 8, 2), projection: Proj::Coarse((8, 2, 2)), folded: (2, 7), tail: Some(TAIL) },
        Level { exact: false, height_log: 10, width_log: 5, ratio_log: 5, rank: 6, commitment: (7, 8, 2), opening: (7, 8, 2), projection: Proj::Fine { constant_term: (9, 2, 2), batched: (7, 8, 2) }, folded: (2, 8), tail: Some(TAIL) },
        Level { exact: false, height_log: 8,  width_log: 5, ratio_log: 5, rank: 6, commitment: (7, 8, 2), opening: (7, 8, 2), projection: Proj::Fine { constant_term: (9, 2, 2), batched: (7, 8, 2) }, folded: (2, 8), tail: Some(TAIL) },
        Level { exact: false, height_log: 9,  width_log: 3, ratio_log: 5, rank: 5, commitment: (7, 8, 2), opening: (7, 8, 2), projection: Proj::Fine { constant_term: (9, 2, 2), batched: (7, 8, 2) }, folded: (2, 7), tail: Some(TAIL) },
        Level { exact: false, height_log: 8,  width_log: 3, ratio_log: 6, rank: 5, commitment: (9, 6, 2), opening: (10, 5, 2), projection: Proj::Fine { constant_term: (9, 2, 2), batched: (10, 5, 2) }, folded: (2, 7), tail: None },
    ],
    last: last(4),
    nb: [
        [227789.53476400094, 1141.2742878028928, 9693644.818511043],
        [172485.7071585933, 1140.5608269618942, 2585234.84115138],
        [62994.60042733821, 808.9585897930747, f64::INFINITY],
        [55668.664650770996, 931.3624428760266, f64::INFINITY],
        [33696.222651804754, 939.6733474990126, f64::INFINITY],
        [23234.15309409835, 936.5879563607467, f64::INFINITY],
        [54100.36354776186, 53677.4432699621, f64::INFINITY],
        [299978.7278791615, 634592.5579763759, f64::INFINITY],
    ],
};

fn rec((base_log, chunks, rank): Rec, tail: Option<Rec>) -> AuxRecursionConfig {
    assert!(tail.is_none() || rank.is_power_of_two(), "a rank-{rank} recursion with a tail fails rokoko's verifier");
    AuxRecursionConfig {
        decomposition_base_log: base_log,
        decomposition_chunks: chunks,
        rank,
        next: tail.map(|t| Box::new(rec(t, None))),
    }
}

fn aux(level: &Level, next: AuxConfig) -> AuxSumcheckConfig {
    let r = |x: Rec| rec(x, level.tail);
    AuxSumcheckConfig {
        exact_projection_norm: level.exact,
        witness_height: 1 << level.height_log,
        witness_width: 1 << level.width_log,
        projection_ratio: 1 << level.ratio_log,
        projection_height: 1 << 8,
        basic_commitment_rank: level.rank,
        nof_openings: OPENINGS,
        commitment_recursion: r(level.commitment),
        opening_recursion: r(level.opening),
        projection_recursion: match level.projection {
            Proj::Coarse(p) => AuxProjection::Coarse(r(p)),
            Proj::Fine { constant_term, batched } => AuxProjection::Fine {
                recursion_constant_term: r(constant_term),
                recursion_batched_projection: r(batched),
            },
        },
        witness_decomposition_chunks: level.folded.0,
        witness_decomposition_base_log: level.folded.1,
        next: Some(Box::new(next)),
    }
}

/// The tree's extent, padded to the shortest witness a chain commits.
pub fn witness_len(cfg: &Config) -> usize {
    extent(&Shape::new(cfg), cfg.l()).next_power_of_two().max(1 << 22)
}

/// The chain whose root holds the tree `cfg` builds.
pub fn chain(cfg: &Config) -> SumcheckConfig {
    let inst = match witness_len(cfg).ilog2() {
        22 => &MEDIUM,
        23 => &LARGE,
        k => panic!("no chain commits a 2^{k} witness"),
    };
    let root = inst.levels.iter().rev().fold(AuxConfig::Simple(inst.last.clone()), |next, level| AuxConfig::Sumcheck(aux(level, next)));
    let AuxConfig::Sumcheck(root) = root else { unreachable!() };
    let mut chain = root.generate_config();
    assign_norm_bounds(&mut chain, &inst.nb);
    match chain {
        Chain::Sumcheck(c) => c,
        _ => unreachable!("the root is a sumcheck level"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn composes(c: &SumcheckConfig) {
        assert_eq!(c.nof_openings, OPENINGS);
        assert!(c.exact_projection_norm && c.projection_norm_scope().is_some());
        let (mut level, mut depth) = (c, 1);
        while let Some(next) = level.next.as_deref() {
            depth += 1;
            let (h, w) = match next {
                Chain::Sumcheck(n) => (n.witness_height, n.witness_width),
                Chain::Simple(n) => (n.witness_height, n.witness_width),
                Chain::Intermediate(n) => (n.witness_height, n.witness_width),
            };
            assert_eq!(level.composed_witness_length, h * w, "level {}", depth - 2);
            match next {
                Chain::Sumcheck(n) => level = n,
                _ => break,
            }
        }
        assert_eq!(depth, 8);
    }

    #[test]
    fn every_level_composes_into_the_next() {
        let [m, h, l] = [Config::data_50(), Config::data_100(), Config::data_200()].map(|c| chain(&c));
        [&m, &h, &l].into_iter().for_each(composes);
        assert_eq!((m.witness_height, m.witness_width), (1 << 14, 1 << 8));
        assert_eq!((h.witness_height, h.witness_width), (1 << 14, 1 << 8));
        assert_eq!((l.witness_height, l.witness_width), (1 << 15, 1 << 8));
        assert_eq!(m.composed_witness_length, l.composed_witness_length);
    }

    #[test]
    #[should_panic(expected = "a rank-3 recursion with a tail fails")]
    fn a_rank_3_recursion_is_refused() {
        rec((7, 8, 3), Some(TAIL));
    }

    #[test]
    #[should_panic(expected = "no chain commits a 2^24 witness")]
    fn twice_data_200_has_no_chain() {
        let c = Config::data_200();
        chain(&Config { rows: 2 * c.rows, ..c });
    }
}
