//! Tree layers in one committed vector, each self-aligned as `WitnessBuilder` would place it, and
//! the leaf-group slack in the first aligned gap after the leaves.
//! The big layer 1 goes last, so the thin layers 2+ pack in behind the leaves.

use rokoko::common::matrix::VerticallyAlignedMatrix;
use rokoko::common::ring_arithmetic::RingElement;
use rokoko::protocol::snark::Region;

use crate::tree::Shape;
#[cfg(test)]
use crate::tree::Tree;

pub struct Witness {
    pub matrix: VerticallyAlignedMatrix<RingElement>,
    /// `segments[l]` holds tree level `l`.
    pub segments: Vec<Region>,
}

pub fn placement_order(layers: usize) -> Vec<usize> {
    (0..1).chain(2..layers).chain(1..2).collect()
}

pub fn layer_dims(shape: &Shape, leaf_nodes: usize) -> Vec<usize> {
    let sizes = shape.layer_sizes(leaf_nodes);
    placement_order(sizes.len()).into_iter().map(|l| sizes[l]).collect()
}

/// `(start, len)` of each of `dims`, self-aligned behind the last.
fn placed(dims: &[usize]) -> Vec<(usize, usize)> {
    let mut cursor = 0;
    dims.iter()
        .map(|&len| {
            let start = usize::next_multiple_of(cursor, len);
            cursor = start + len;
            (start, len)
        })
        .collect()
}

pub fn layer_regions(dims: &[usize], witness_len: usize) -> Vec<Region> {
    placed(dims).into_iter().map(|(start, len)| Region::new(start, len, witness_len)).collect()
}

pub fn layer_segments(shape: &Shape, leaf_nodes: usize, witness_len: usize) -> Vec<Region> {
    let placed = layer_regions(&layer_dims(shape, leaf_nodes), witness_len);
    let mut segments = placed.clone();
    for (slot, l) in placement_order(placed.len()).into_iter().enumerate() {
        segments[l] = placed[slot];
    }
    segments
}

/// One element per group of `2^group_log` leaf columns, in the first aligned gap after the leaves.
fn slack_at(shape: &Shape, leaf_nodes: usize) -> (usize, usize) {
    let layers = placed(&layer_dims(shape, leaf_nodes));
    let len = leaf_nodes >> shape.group_log;
    let mut start = layers[0].1.next_multiple_of(len);
    while let Some(&(s, l)) = layers.iter().find(|&&(s, l)| start < s + l && s < start + len) {
        start = (s + l).next_multiple_of(len);
    }
    (start, len)
}

pub fn slack_segment(shape: &Shape, leaf_nodes: usize, witness_len: usize) -> Region {
    let (start, len) = slack_at(shape, leaf_nodes);
    Region::new(start, len, witness_len)
}

/// Where the last region, layer or slack, ends.
pub fn extent(shape: &Shape, leaf_nodes: usize) -> usize {
    let (start, len) = slack_at(shape, leaf_nodes);
    let layers = placed(&layer_dims(shape, leaf_nodes));
    layers.iter().map(|(s, l)| s + l).fold(start + len, usize::max)
}

/// The shortest witness the aligned regions fit.
#[cfg(test)]
pub fn fitting_len(shape: &Shape, leaf_nodes: usize) -> usize {
    extent(shape, leaf_nodes).next_power_of_two()
}

/// `rest`, the witness from `at` on, cut into the disjoint `regions` in their order, and the gaps.
pub fn carve<'a, T>(mut rest: &'a mut [T], mut at: usize, regions: &[Region]) -> (Vec<&'a mut [T]>, Vec<&'a mut [T]>) {
    let mut order: Vec<usize> = (0..regions.len()).collect();
    order.sort_by_key(|&i| regions[i].start());
    let (mut pieces, mut gaps) = (Vec::new(), Vec::new());
    for i in order {
        let (gap, tail) = std::mem::take(&mut rest).split_at_mut(regions[i].start() - at);
        let (piece, tail) = tail.split_at_mut(regions[i].len());
        gaps.push(gap);
        pieces.push((i, piece));
        (rest, at) = (tail, regions[i].start() + regions[i].len());
    }
    gaps.push(rest);
    pieces.sort_by_key(|p| p.0);
    (pieces.into_iter().map(|p| p.1).collect(), gaps)
}

/// A copy of what `into_witness` hands the commitment, for tests that tamper with it.
#[cfg(test)]
pub fn place_witness(tree: &Tree, height: usize, width: usize) -> Witness {
    assert_eq!(height * width, tree.witness().len(), "the tree was built for another witness");
    let matrix = VerticallyAlignedMatrix { data: tree.witness().to_vec(), width, height, used_cols: width };
    Witness { matrix, segments: tree.segments().to_vec() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::group_norm::slack_element;
    use crate::proof::norm::leaf_norms;
    use crate::proof::tests::{instance, TINY};
    use rokoko::common::ring_arithmetic::Representation;
    use rokoko::protocol::project_coarse::prepare_i16_witness;
    use rokoko::protocol::snark::WitnessBuilder;

    #[test]
    fn placement_mirrors_the_witness_builder_and_the_slack_fills_a_gap() {
        rokoko::common::init_common();
        let zero = RingElement::zero(Representation::IncompleteNTT);
        let (cfg, _, tree) = instance(3, 0x1A7);
        let (h, w) = TINY;
        let mut builder = WitnessBuilder::new(h, w);
        let mut regions = tree.segments().to_vec();
        for l in placement_order(tree.layers().len()) {
            regions[l] = builder.push(tree.layer(l));
        }
        assert_eq!(tree.segments(), regions);
        assert_eq!(tree.segments(), layer_segments(&tree.shape(), cfg.l(), h * w));
        let mut want = builder.finish().data;
        let norms = leaf_norms(&tree.shape(), cfg.l(), h * w);
        assert!(want[norms.slack().range()].iter().all(|x| x == &zero), "the slack overlaps a layer");
        let roots = norms.roots(&norms.norms(tree.layer(0)));
        for (x, roots) in want[norms.slack().range()].iter_mut().zip(roots.chunks(norms.squares())) {
            *x = slack_element(roots);
        }
        assert!(tree.witness() == want);
    }

    #[test]
    fn the_i16_form_is_rokokos() {
        rokoko::common::init_common();
        let (cfg, _, tree) = instance(3, 0x116);
        let slack = leaf_norms(&tree.shape(), cfg.l(), TINY.0 * TINY.1).slack();
        let (w, w16) = tree.into_witness(TINY.0, TINY.1);
        let want = prepare_i16_witness(&w.matrix);
        assert_eq!((w16.height, w16.width, w16.used_cols), (want.height, want.width, want.used_cols));
        assert!(w16.data.iter().map(|x| x.0).eq(want.data.iter().map(|x| x.0)));
        assert!(w16.data[slack.range()].iter().filter(|x| x.0.iter().all(|&c| c == 0)).count() < slack.len() / 2);
    }

    #[test]
    fn data_50_fits_the_medium_chain() {
        let cfg = Config::data_50();
        let (n, l, leaves) = (1 << 22, cfg.l(), 1 << 20);
        assert_eq!(cfg.blocks() * l, leaves);
        assert_eq!(crate::proof::instantiation::witness_len(&cfg), n);
        let shape = Shape::new(&cfg);
        let segments = layer_segments(&shape, l, n);
        assert_eq!((segments[0].start(), segments[0].len()), (0, leaves));
        assert_eq!((segments[1].start(), segments[1].len()), (leaves + 128 * l, 128 * l));
        assert!(segments[2..].iter().all(|r| r.start() >= leaves && r.range().end <= leaves + 32 * l));
        let slack = slack_segment(&shape, l, n);
        assert_eq!((slack.start(), slack.len()), (leaves + 32 * l, l));
        assert_eq!(extent(&shape, l), leaves + 256 * l);
    }

    #[test]
    fn data_100_and_data_200_fill_half_their_chains_with_leaves() {
        for (cfg, n) in [(Config::data_100(), 1 << 22), (Config::data_200(), 1 << 23)] {
            let (l, leaves) = (cfg.l(), n / 2);
            assert_eq!(cfg.blocks() * l, leaves);
            assert_eq!(extent(&Shape::new(&cfg), l), leaves + 256 * l);
        }
    }
}
