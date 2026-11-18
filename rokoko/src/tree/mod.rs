//! Merkle tree over binary-decomposed Ajtai hashes: layer 0 is the leaf columns, layer `l`
//! the digit planes of `at(l)` applied to layer `l - 1`, and the root is not decomposed.

// Read by the claims and openings, still to be ported.
#![allow(dead_code)]

#[cfg(all(target_arch = "x86_64", target_feature = "avx512ifma", target_feature = "avx512bw", target_feature = "bmi2"))]
mod binary_ntt;
pub mod digits;
pub mod dissemination;
#[cfg(feature = "debug-hardness")]
mod hardness;
pub mod matrices;
pub mod opening;

use std::mem::MaybeUninit;

use rokoko::common::config::DEGREE;
use rokoko::common::matrix::VerticallyAlignedMatrix;
use rokoko::common::ring_arithmetic::{incomplete_ntt_dot_into, incomplete_ntt_dot_many_into, Representation, RingElement};
use rokoko::protocol::project_coarse::Signed16RingElement;
use rokoko::protocol::snark::Region;

use crate::config::{Config, DigitFormat};
use crate::encode::ring_encode::RingLift;
use crate::encode::{num_threads, run_all};
use crate::group_norm::{slack_element, slack_i16};
use crate::proof::layout::{carve, extent, layer_segments, Witness};
use crate::proof::norm::leaf_norms;
use digits::{digest_is_shippable, fence, join, split_into, split_streamed, zeroed_slot};
use matrices::AjtaiMatrices;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub blocks: usize,
    /// Values in a leaf column.
    pub rows: usize,
    pub a0: DigitFormat,
    pub a1: DigitFormat,
    pub a2: DigitFormat,
    /// Leaf columns per norm group: `2^group_log`.
    pub group_log: u32,
    pub norm_cap: u64,
    pub norm_squares: usize,
    pub norm_reps: usize,
    #[cfg(feature = "debug-hardness")]
    pub group_bound: u64,
    #[cfg(feature = "debug-hardness")]
    pub digit_bound: u64,
    #[cfg(feature = "debug-hardness")]
    pub primes: (u64, u64),
}

impl Shape {
    pub fn new(cfg: &Config) -> Self {
        Shape {
            blocks: cfg.blocks(),
            rows: cfg.rows,
            a0: cfg.a0_digits(),
            a1: cfg.a1_digits(),
            a2: cfg.a2_digits(),
            group_log: cfg.group_log,
            norm_cap: cfg.norm_cap(),
            norm_squares: cfg.norm_squares,
            norm_reps: cfg.norm_reps,
            #[cfg(feature = "debug-hardness")]
            group_bound: cfg.group_bound(),
            #[cfg(feature = "debug-hardness")]
            digit_bound: 1 << (cfg.base_log - 1),
            #[cfg(feature = "debug-hardness")]
            primes: (cfg.a1_prime, cfg.a2_prime),
        }
    }

    pub fn digits_at(&self, level: usize) -> DigitFormat {
        match level {
            0 => panic!("the leaf layer is not a digest"),
            1 => self.a0,
            2 => self.a1,
            _ => self.a2,
        }
    }

    /// Digests per node: `A0` has two rows.
    pub fn level_rank(&self, level: usize) -> usize {
        if level == 1 { 2 } else { 1 }
    }

    pub fn node_width(&self, level: usize) -> usize {
        self.level_rank(level) * self.digits_at(level).stride
    }

    pub fn layer_sizes(&self, leaf_nodes: usize) -> Vec<usize> {
        let mut sizes = vec![leaf_nodes * self.blocks, leaf_nodes * self.node_width(1)];
        let mut nodes = leaf_nodes / 2;
        sizes.push(nodes * self.node_width(2));
        while nodes > 2 {
            nodes /= 2;
            sizes.push(nodes * self.node_width(sizes.len()));
        }
        sizes
    }
}

/// The committed vector, in both forms, once the lift has written its leading `len` slots.
pub struct Leaves {
    witness: Box<[MaybeUninit<RingElement>]>,
    witness_i16: Box<[MaybeUninit<Signed16RingElement>]>,
    len: usize,
}

impl Leaves {
    /// `lift` of `cw` at the head of an `n`-element committed vector; `Tree::build` writes the rest.
    pub fn lift(lift: &RingLift, cw: &[u64], n: usize) -> Leaves {
        let (blocks, l) = lift.shape();
        let len = blocks * l;
        assert!(len <= n, "{len} leaves overflow the {n}-element witness");
        let (mut witness, mut witness_i16) = (Box::new_zeroed_slice(n), Box::new_zeroed_slice(n));
        lift.lift_into(cw, &mut witness[..len], &mut witness_i16[..len]);
        Leaves { witness, witness_i16, len }
    }
}

pub struct Tree {
    shape: Shape,
    /// Level `l` at `segments[l]`, zero elsewhere.
    witness: Vec<RingElement>,
    /// `prepare_i16_witness` of `witness`.
    witness_i16: Vec<Signed16RingElement>,
    segments: Vec<Region>,
    slack: Region,
    root: RingElement,
}

type Slots<'a> = (&'a mut [MaybeUninit<RingElement>], &'a mut [MaybeUninit<Signed16RingElement>]);

impl Tree {
    /// Every level at its `layer_segments` place behind the leaves, the leaf-group slack at its
    /// place, the gaps zeroed.
    pub fn build(m: &AjtaiMatrices, leaves: Leaves) -> Tree {
        let shape = m.shape;
        let Leaves { mut witness, mut witness_i16, len } = leaves;
        let n = witness.len();
        assert_eq!(len % shape.blocks, 0, "leaves must be whole columns");
        let leaf_nodes = len / shape.blocks;
        assert!(leaf_nodes.is_power_of_two());
        // below 4 no arity-2 layer feeds the root
        assert!(leaf_nodes >= 4, "tree needs at least 4 leaf columns, got {leaf_nodes}");
        let need = extent(&shape, leaf_nodes);
        assert!(need <= n, "the tree needs {need} elements, the chain commits {n}");
        let segments = layer_segments(&shape, leaf_nodes, n);
        let norms = leaf_norms(&shape, leaf_nodes, n);
        let sizes: Vec<usize> = segments.iter().map(Region::len).collect();
        let top = sizes.len() - 1;
        assert_eq!(sizes[top], m.a2.width, "top layer does not feed the root");
        let nodes = |l: usize| sizes[l] / shape.node_width(l);
        // each thread owns the subtrees of a band of level-`fused` nodes; the few above are serial
        let threads = num_threads();
        let fused = (1..=top).rev().find(|&l| nodes(l) >= 4 * threads).unwrap_or(1);
        let band = nodes(fused).div_ceil(threads);
        let chunk = |l: usize| sizes[l] / nodes(fused) * band;
        let (leaves, rest) = witness.split_at_mut(len);
        let (leaves_i16, rest_i16) = witness_i16.split_at_mut(len);
        // SAFETY: the lift wrote the leading `len` slots of both.
        let (leaves, leaves_i16) = unsafe { (written(leaves), written(leaves_i16)) };
        let regions = [&segments[1..], &[norms.slack()]].concat();
        let (mut levels, gaps) = carve(rest, len, &regions);
        let (mut levels_i16, gaps_i16) = carve(rest_i16, len, &regions);
        gaps.into_iter().flatten().for_each(zeroed_slot);
        drop(gaps_i16);
        let (slack, slack16) = (levels.pop().unwrap(), levels_i16.pop().unwrap());
        let energies = norms.norms_i16(leaves_i16);
        let largest = *energies.iter().max().unwrap();
        assert!(
            largest <= shape.norm_cap,
            "largest leaf group norm exceeds the cap: data is not random-looking ({largest} > {})",
            shape.norm_cap
        );
        let roots = norms.roots(&energies);
        for ((x, x16), roots) in slack.iter_mut().zip(slack16).zip(roots.chunks_exact(norms.squares())) {
            x.write(slack_element(roots));
            x16.write(slack_i16(roots));
        }
        let mut spare: Vec<Slots> = levels.into_iter().zip(levels_i16).collect();
        let mut bands: Vec<_> = spare[..fused]
            .iter_mut()
            .enumerate()
            .map(|(l, (x, x16))| x.chunks_mut(chunk(l + 1)).zip(x16.chunks_mut(chunk(l + 1))))
            .collect();
        run_all(leaves.chunks(chunk(0)).map(|x| {
            let mut out: Vec<Slots> = bands.iter_mut().map(|b| b.next().unwrap()).collect();
            move || {
                let mut kernel = Kernel::new(m, fused);
                for i in 0..out[fused - 1].0.len() / shape.node_width(fused) {
                    kernel.subtree(fused, i, &mut out, x);
                }
                fence();
            }
        }));
        for i in 0..nodes(top) {
            subtree(m, top, i, fused, &mut spare, leaves);
        }
        drop(spare);
        // SAFETY: the lift wrote the leaves, every node of every level was written, below `fused`
        // by exactly one band, the slack was written and the gaps between them are zeroed.
        let (witness, witness_i16) = unsafe { (witness.assume_init().into_vec(), witness_i16.assume_init().into_vec()) };
        let root = m.hash(top + 1, 0, &witness[segments[top].range()]);
        assert!(digest_is_shippable(&root, shape.a2), "root is not in the shipped digest format");
        let slack = norms.slack();
        let tree = Tree { shape, witness, witness_i16, segments, slack, root };
        debug_assert_eq!(tree.extent(), need);
        #[cfg(feature = "debug-hardness")]
        hardness::report(m, &tree, largest);
        tree
    }

    pub fn shape(&self) -> Shape {
        self.shape
    }

    pub fn root(&self) -> &RingElement {
        &self.root
    }

    pub fn witness(&self) -> &[RingElement] {
        &self.witness
    }

    pub fn segments(&self) -> &[Region] {
        &self.segments
    }

    pub fn layer(&self, level: usize) -> &[RingElement] {
        &self.witness[self.segments[level].range()]
    }

    pub fn witness_i16(&self) -> &[Signed16RingElement] {
        &self.witness_i16
    }

    pub fn slack(&self) -> Region {
        self.slack
    }

    pub fn extent(&self) -> usize {
        self.segments.iter().chain([&self.slack]).map(|r| r.start() + r.len()).max().unwrap()
    }

    pub fn layers(&self) -> impl ExactSizeIterator<Item = &[RingElement]> + '_ {
        self.segments.iter().map(|r| &self.witness[r.range()])
    }

    /// `join` of node `idx`'s planes; the root is kept whole in `root()`.
    pub fn node_values(&self, level: usize, idx: usize) -> Vec<RingElement> {
        let (fmt, width) = (self.shape.digits_at(level), self.shape.node_width(level));
        join(&self.layer(level)[idx * width..][..width], fmt)
    }

    /// The committed vector as a `height × width` matrix, and its i16 form.
    pub fn into_witness(self, height: usize, width: usize) -> (Witness, VerticallyAlignedMatrix<Signed16RingElement>) {
        assert_eq!(height * width, self.witness.len(), "the tree was built for another witness");
        let matrix = VerticallyAlignedMatrix { data: self.witness, width, height, used_cols: width };
        let matrix_i16 = VerticallyAlignedMatrix { data: self.witness_i16, width, height, used_cols: width };
        (Witness { matrix, segments: self.segments }, matrix_i16)
    }
}

/// Sound once every slot of `x` is written.
unsafe fn written<T>(x: &[MaybeUninit<T>]) -> &[T] {
    unsafe { &*(x as *const [MaybeUninit<T>] as *const [T]) }
}

struct Kernel<'a> {
    m: &'a AjtaiMatrices,
    a0: Vec<RingElement>,
    live: Vec<RingElement>,
    digests: Vec<Vec<RingElement>>,
}

impl<'a> Kernel<'a> {
    fn new(m: &'a AjtaiMatrices, top: usize) -> Self {
        let (shape, rank) = (m.shape, m.a0.height);
        let a0 = (0..m.a0.width).flat_map(|k| (0..rank).map(move |r| m.a0.row(r)[k].clone())).collect();
        let widest = (1..=top).map(|l| shape.node_width(l)).max().unwrap();
        let zero = RingElement::zero(Representation::IncompleteNTT);
        let digests = (0..=top).map(|l| vec![zero.clone(); if l == 0 { 0 } else { shape.level_rank(l) }]).collect();
        Kernel { m, a0, live: vec![zero; widest], digests }
    }

    fn subtree(&mut self, level: usize, i: usize, layers: &mut [Slots], leaves: &[RingElement]) {
        let shape = self.m.shape;
        let mut digests = std::mem::take(&mut self.digests[level]);
        digests.iter_mut().for_each(|d| d.v = [0; DEGREE]);
        if level == 1 {
            let (arity, rank) = (self.m.a0.width, digests.len());
            incomplete_ntt_dot_many_into(&mut digests, &leaves[i * arity..][..arity], 1, &self.a0, rank, arity);
        } else {
            let (row, below, fmt) = (self.m.at(level).row(0), shape.node_width(level - 1), shape.digits_at(level - 1));
            let per = row.len() / below;
            for (j, row) in row.chunks_exact(below).enumerate() {
                self.subtree(level - 1, i * per + j, layers, leaves);
                for (a, x) in row.chunks_exact(fmt.stride).zip(self.live.chunks_exact(fmt.stride)) {
                    incomplete_ntt_dot_into(&mut digests[0], a, 1, x, 1, fmt.used);
                }
            }
        }
        let (fmt, width) = (shape.digits_at(level), shape.node_width(level));
        let (out, out_i16) = &mut layers[level - 1];
        let planes = out[i * width..][..width].chunks_exact_mut(fmt.stride);
        let planes_i16 = out_i16[i * width..][..width].chunks_exact_mut(fmt.stride);
        let live = self.live.chunks_exact_mut(fmt.stride);
        for (((d, planes), planes_i16), live) in digests.iter().zip(planes).zip(planes_i16).zip(live) {
            let (planes, zero) = planes.split_at_mut(fmt.used);
            split_streamed(d, fmt, &mut live[..fmt.used], planes, &mut planes_i16[..fmt.used]);
            zero.iter_mut().for_each(zeroed_slot);
        }
        self.digests[level] = digests;
    }
}

/// Node `i` of `level`, after its children above `floor` depth-first, so it reads them from cache.
/// `layers[l - 1]` holds level `l`.
fn subtree(m: &AjtaiMatrices, level: usize, i: usize, floor: usize, layers: &mut [Slots], leaves: &[RingElement]) {
    let (arity, width) = (m.at(level).width, m.shape.node_width(level));
    let (below, here) = layers.split_at_mut(level - 1);
    let x = if level == 1 {
        &leaves[i * arity..][..arity]
    } else {
        let per = arity / m.shape.node_width(level - 1);
        if level - 1 > floor {
            (i * per..(i + 1) * per).for_each(|c| subtree(m, level - 1, c, floor, below, leaves));
        }
        // SAFETY: the children were written above, or by the bands when at `floor`.
        unsafe { written(&below[level - 2].0[i * arity..][..arity]) }
    };
    let fmt = m.shape.digits_at(level);
    let (out, out_i16) = &mut here[0];
    let planes = out[i * width..][..width].chunks_exact_mut(fmt.stride);
    let planes_i16 = out_i16[i * width..][..width].chunks_exact_mut(fmt.stride);
    for (r, (planes, planes_i16)) in planes.zip(planes_i16).enumerate() {
        split_into(&m.hash(level, r, x), fmt, planes, Some(planes_i16));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::rs_encode::RsCode;
    use crate::proof::layout::fitting_len;
    use crate::sampler::sample_data;
    use matrices::hash_node;

    /// `blocks = 8`, `2^(m_log + 1)` leaf columns, in at least two norm groups.
    pub(super) fn small(m_log: u32) -> Config {
        let base = Config::default();
        let cfg = Config { rows: 128, m_log, group_log: base.group_log.min(m_log), ..base };
        cfg.validate();
        cfg
    }

    /// In the shortest witness it fits.
    pub(super) fn instance(cfg: &Config, seed: u64) -> (AjtaiMatrices, Tree) {
        let cw = RsCode::new(cfg).encode_table(&sample_data(cfg, seed), cfg.rows);
        let m = AjtaiMatrices::new(cfg);
        let n = fitting_len(&m.shape, cfg.l());
        let tree = Tree::build(&m, Leaves::lift(&RingLift::new(cfg), &cw, n));
        (m, tree)
    }

    fn check(cfg: &Config) {
        let (m, tree) = instance(cfg, 0x7EE);
        let (shape, layers) = (tree.shape(), tree.layers().collect::<Vec<_>>());
        let lens: Vec<usize> = layers.iter().map(|l| l.len()).collect();
        assert_eq!(lens, shape.layer_sizes(cfg.l()));
        for level in 1..layers.len() {
            let (rows, input) = (m.at(level), layers[level - 1]);
            let fmt = shape.digits_at(level);
            assert_eq!(rows.height, shape.level_rank(level));
            for (idx, x) in input.chunks_exact(rows.width).enumerate() {
                let values = tree.node_values(level, idx);
                for (r, v) in values.iter().enumerate() {
                    assert_eq!(&hash_node(rows.row(r), x), v, "level {level} node {idx} row {r}");
                    assert!(level == 1 || digest_is_shippable(v, fmt), "level {level} node {idx}");
                }
            }
            for (i, p) in layers[level].iter().enumerate() {
                assert_eq!(p.representation, Representation::IncompleteNTT);
                let mut c = p.clone();
                c.to_representation(Representation::Coefficients);
                assert!(c.v.iter().all(|&b| b < 2), "level {level} plane {i} is not binary");
                assert!(i % fmt.stride < fmt.used || c.v.iter().all(|&b| b == 0), "level {level} plane {i}");
            }
        }
        let top = layers.last().unwrap();
        assert_eq!(top.len(), m.a2.width);
        assert_eq!(&hash_node(m.a2.row(0), top), tree.root());
        assert!(digest_is_shippable(tree.root(), shape.a2));
    }

    #[test]
    fn every_node_hashes_its_children() {
        rokoko::common::init_common();
        for m_log in [1, 3, 4, 8] {
            check(&small(m_log));
        }
    }

    #[test]
    fn same_config_same_matrices_and_root() {
        rokoko::common::init_common();
        let cfg = small(3);
        let ((m, a), (n, b)) = (instance(&cfg, 1), instance(&cfg, 1));
        assert_eq!((&m.a0.data, &m.a1.data, &m.a2.data), (&n.a0.data, &n.a1.data, &n.a2.data));
        assert_ne!(m.a0.row(0), m.a0.row(1));
        assert_eq!(a.root(), b.root());
        assert_ne!(a.root(), instance(&cfg, 2).1.root());
    }

    #[test]
    #[should_panic(expected = "at least 4 leaf columns")]
    fn two_columns_are_refused() {
        rokoko::common::init_common();
        let cfg = small(1);
        let m = AjtaiMatrices::new(&cfg);
        let (len, n) = (2 * cfg.blocks(), 64);
        let mut witness = Box::new_zeroed_slice(n);
        witness[..len].iter_mut().for_each(|x| {
            x.write(RingElement::zero(Representation::IncompleteNTT));
        });
        Tree::build(&m, Leaves { witness, witness_i16: Box::new_zeroed_slice(n), len });
    }
}
