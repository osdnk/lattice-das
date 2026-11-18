//! Dissemination ships every column as its own one-path opening, paying its own header and histograms.

use super::digits::sub_scalar;
use super::opening::FIRST_SIBLING_LEVEL;
use super::Tree;
use crate::config::Config;
use crate::encode::ring_encode::RingLift;
use crate::encode::{num_threads, run_all};
use crate::wire::{Block, Messages, Role};

struct Columns<'a> {
    tree: &'a Tree,
    lift: &'a RingLift,
    lens: [usize; 4],
    siblings: Vec<Vec<Block>>,
}

impl<'a> Columns<'a> {
    fn new(cfg: &Config, tree: &'a Tree, lift: &'a RingLift) -> Self {
        let shape = tree.shape();
        let siblings = (FIRST_SIBLING_LEVEL..tree.layers().len())
            .map(|level| {
                let (fmt, nodes) = (shape.digits_at(level), tree.layer(level).len() / shape.node_width(level));
                let block = |i: usize| {
                    let words = tree.packed(level, i);
                    match fmt.offset {
                        0 => Block::shared(Role::Fat, words.concat()),
                        o => Block::shared(Role::Slim, words.iter().flat_map(|w| sub_scalar(w, o)).collect()),
                    }
                };
                let band = nodes.div_ceil(num_threads()).max(1);
                let tasks = (0..nodes).step_by(band).map(|a| move || (a..nodes.min(a + band)).map(block).collect::<Vec<_>>());
                run_all(tasks).into_iter().flatten().collect()
            })
            .collect();
        Columns { tree, lift, lens: [FIRST_SIBLING_LEVEL, 1, shape.rows, cfg.l_log() as usize], siblings }
    }

    fn message<'m>(&self, c: usize, out: &'m mut Messages) -> &'m [u8] {
        let blocks = self.tree.shape().blocks;
        let leaf = Block::new(Role::Leaf, self.lift.column_values_i16(&self.tree.layer_i16(0)[c * blocks..][..blocks]));
        let path: Vec<&Block> = std::iter::once(&leaf)
            .chain(self.siblings.iter().enumerate().map(|(t, nodes)| &nodes[(c >> t) ^ 1]))
            .collect();
        out.write(&self.lens, &path)
    }
}

/// `|open([c])|` for every column `c`.
pub fn open_all(cfg: &Config, tree: &Tree, lift: &RingLift) -> Vec<usize> {
    let (columns, n) = (Columns::new(cfg, tree, lift), tree.layer(0).len() / tree.shape().blocks);
    let (band, columns) = (n.div_ceil(num_threads()).max(1), &columns);
    let tasks = (0..n).step_by(band).map(|a| {
        move || {
            let mut out = Messages::default();
            (a..n.min(a + band)).map(|c| columns.message(c, &mut out).len()).collect::<Vec<_>>()
        }
    });
    run_all(tasks).into_iter().flatten().collect()
}

/// `D_paths = Σ_c |open([c])| - D_codeword`: what the column messages add to the codeword they carry.
pub fn paths_bytes(cfg: &Config, messages: &[usize]) -> u64 {
    messages.iter().sum::<usize>() as u64 - cfg.codeword_bytes()
}

#[cfg(test)]
mod tests {
    use rokoko::common::config::DEGREE;

    use super::*;
    use crate::tree::digits::pack;
    use crate::tree::opening::Opening;
    use crate::tree::tests::{instance, small};
    use crate::tree::Shape;

    fn fixed_width_paths_bytes(shape: &Shape, leaf_nodes: usize) -> u64 {
        let base = FIRST_SIBLING_LEVEL;
        let per_column: usize = (base..base + leaf_nodes.ilog2() as usize)
            .map(|level| shape.level_rank(level) * (DEGREE * shape.digits_at(level).used).div_ceil(8))
            .sum();
        (leaf_nodes * per_column) as u64
    }

    #[test]
    fn every_column_pays_its_own_path() {
        rokoko::common::init_common();
        for m_log in [1, 3, 5] {
            let cfg = small(m_log);
            let (_, tree) = instance(&cfg, 0xD15);
            let (shape, lift, cols) = (tree.shape(), RingLift::new(&cfg), cfg.l());
            let alone: Vec<Opening> = (0..cols).map(|c| tree.open(&lift, &[c])).collect();
            let messages = open_all(&cfg, &tree, &lift);
            assert_eq!(messages, alone.iter().map(|o| o.to_bytes(&cfg).len()).collect::<Vec<_>>());
            assert!(alone.iter().all(|o| o.siblings() == cols.ilog2() as usize));
            assert!(alone.iter().all(|o| o.leaf_bits() == cfg.rows * cfg.q_bits()));
            let paths = paths_bytes(&cfg, &messages);
            let bits: usize = alone.iter().map(|o| o.sibling_bits(&shape)).sum();
            let naive: usize = alone.iter().map(|o| o.naive_bits(&shape) - o.leaf_bits()).sum();
            assert_eq!(fixed_width_paths_bytes(&shape, cols), naive as u64 / 8, "m_log {m_log}");
            assert!(paths * 8 >= bits as u64, "m_log {m_log}");
            assert!(paths < naive as u64 / 8 + 128 * cols as u64, "m_log {m_log}");
        }
    }

    fn reference(cfg: &Config, tree: &Tree, lift: &RingLift, c: usize) -> Vec<u8> {
        let shape = tree.shape();
        let digest = |t: usize, s: usize| {
            let level = FIRST_SIBLING_LEVEL + t;
            let fmt = shape.digits_at(level);
            tree.node_values(level, s).iter().map(|v| pack(v, fmt)).collect()
        };
        Opening { paths: vec![tree.path(lift, c, digest)] }.to_bytes(cfg)
    }

    #[test]
    fn every_message_is_the_one_the_opening_encodes() {
        rokoko::common::init_common();
        for m_log in [1, 3, 6] {
            let cfg = small(m_log);
            let (_, tree) = instance(&cfg, 0xD15);
            let lift = RingLift::new(&cfg);
            let columns = Columns::new(&cfg, &tree, &lift);
            let mut out = Messages::default();
            for c in 0..cfg.l() {
                assert_eq!(columns.message(c, &mut out), reference(&cfg, &tree, &lift, c), "m_log {m_log} column {c}");
            }
        }
    }

    #[test]
    #[ignore]
    fn every_data_50_message_is_the_one_the_opening_encodes() {
        use crate::encode::rs_encode::RsCode;
        use crate::proof::instantiation::witness_len;
        use crate::sampler::sample_data;
        use crate::tree::matrices::AjtaiMatrices;
        use crate::tree::Leaves;
        rokoko::common::init_common();
        let cfg = Config::data_50();
        let cw = RsCode::new(&cfg).encode_table(&sample_data(&cfg, 0x5EED), cfg.rows);
        let (m, lift) = (AjtaiMatrices::new(&cfg), RingLift::new(&cfg));
        let tree = Tree::build(&m, Leaves::lift(&lift, &cw, witness_len(&cfg)));
        let t = std::time::Instant::now();
        let lens = open_all(&cfg, &tree, &lift);
        eprintln!("open all {:?}, {} bytes", t.elapsed(), lens.iter().sum::<usize>());
        let (columns, mut out) = (Columns::new(&cfg, &tree, &lift), Messages::default());
        for c in 0..cfg.l() {
            let want = reference(&cfg, &tree, &lift, c);
            assert_eq!((columns.message(c, &mut out), lens[c]), (&want[..], want.len()), "column {c}");
        }
    }

    #[test]
    fn packed_digests_are_the_packed_node_values() {
        rokoko::common::init_common();
        let cfg = small(4);
        let (_, tree) = instance(&cfg, 0xD17);
        let shape = tree.shape();
        for level in 1..tree.layers().len() {
            let fmt = shape.digits_at(level);
            for i in 0..tree.layer(level).len() / shape.node_width(level) {
                let want: Vec<_> = tree.node_values(level, i).iter().map(|v| pack(v, fmt)).collect();
                assert_eq!(tree.packed(level, i), want, "level {level} node {i}");
            }
        }
    }

    #[test]
    fn data_50_ships_two_fat_siblings_then_slim_ones() {
        let cfg = Config::data_50();
        let bytes = |used: usize| (DEGREE * used).div_ceil(8);
        let slim = |a2_levels: usize| bytes(cfg.a1_digits().used) + a2_levels * bytes(cfg.a2_digits().used);
        let (fat, levels) = (bytes(cfg.q_bits()), cfg.l_log() as usize);
        let d_paths = fixed_width_paths_bytes(&Shape::new(&cfg), cfg.l());
        assert_eq!(d_paths, (cfg.l() * (2 * fat + slim(levels - 2))) as u64);
        assert_eq!(d_paths, 4_358_144);
    }
}
