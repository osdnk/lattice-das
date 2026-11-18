//! Sampled leaf columns with their Merkle paths, checked against the packed root.

use rokoko::common::config::{DEGREE, MOD_Q as Q};
use rokoko::common::hash::HashWrapper;
use rokoko::common::ring_arithmetic::{Representation, RingElement};
use rokoko::protocol::project_coarse::Signed16RingElement;

use super::digits::{digest_is_shippable, pack, split, unpack, word_bits};
use super::matrices::AjtaiMatrices;
use super::{Shape, Tree};
use crate::config::{Config, DigitFormat};
use crate::encode::ring_encode::RingLift;
use crate::wire::{self, Decoder, Encoder, Role, Wire};

pub type Digest = [u64; DEGREE];

pub(super) const FIRST_SIBLING_LEVEL: usize = 1;

#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub(super) col: usize,
    pub(super) column: Vec<u64>,
    pub(super) siblings: Vec<Vec<Digest>>,
}

/// One full path per draw, in draw order, repeats included.
#[derive(Clone, Debug, PartialEq)]
pub struct Opening {
    pub(super) paths: Vec<Path>,
}

pub fn sample_columns(root: &RingElement, count: usize, leaf_nodes: usize) -> Vec<usize> {
    let mut hw = HashWrapper::new();
    hw.update_with_ring_element(root);
    (0..count).map(|_| (hw.sample_u64() % leaf_nodes as u64) as usize).collect()
}

impl Tree {
    /// The statement.
    pub fn packed_root(&self) -> Digest {
        pack(&self.root, self.shape.a2)
    }

    /// Opens the `count` columns its own root challenges.
    pub fn open_sampled(&self, lift: &RingLift, count: usize) -> Opening {
        self.open(lift, &sample_columns(&self.root, count, self.layer(0).len() / self.shape.blocks))
    }

    pub fn open(&self, lift: &RingLift, cols: &[usize]) -> Opening {
        let leaf_nodes = self.layer(0).len() / self.shape.blocks;
        assert!(!cols.is_empty() && cols.iter().all(|&c| c < leaf_nodes), "column index out of range");
        let digest = |t: usize, s: usize| self.packed(FIRST_SIBLING_LEVEL + t, s);
        Opening { paths: cols.iter().map(|&c| self.path(lift, c, &digest)).collect() }
    }

    pub fn layer_i16(&self, level: usize) -> &[Signed16RingElement] {
        &self.witness_i16[self.segments[level].range()]
    }

    pub fn packed(&self, level: usize, idx: usize) -> Vec<Digest> {
        let (fmt, width) = (self.shape.digits_at(level), self.shape.node_width(level));
        let planes = &self.layer_i16(level)[idx * width..][..width];
        planes
            .chunks_exact(fmt.stride)
            .map(|planes| {
                let mut x = RingElement::new(Representation::StridedCoefficients);
                for (i, plane) in planes[..fmt.used].iter().enumerate() {
                    x.v.iter_mut().zip(&plane.0).for_each(|(c, &b)| *c |= (b as u64) << i);
                }
                x.to_representation(match fmt.offset {
                    0 => Representation::IncompleteNTT,
                    _ => Representation::Coefficients,
                });
                x.v
            })
            .collect()
    }

    /// The sibling at level `FIRST_SIBLING_LEVEL + t` is node `(c >> t) ^ 1`, digested by `digest(t, node)`.
    pub(super) fn path(&self, lift: &RingLift, c: usize, digest: impl Fn(usize, usize) -> Vec<Digest>) -> Path {
        let blocks = self.shape.blocks;
        let column = lift.column_values(&self.layer(0)[c * blocks..][..blocks]);
        let siblings = (0..self.layers().len() - FIRST_SIBLING_LEVEL).map(|t| digest(t, (c >> t) ^ 1)).collect();
        Path { col: c, column, siblings }
    }
}

/// The columns a root challenges, `None` for a root outside the shipped digest format.
pub fn challenged(cfg: &Config, root: &Digest) -> Option<Vec<usize>> {
    let statement = unpack(root, cfg.a2_digits())?;
    Some(sample_columns(&statement, cfg.required_paths(), cfg.l()))
}

fn ensure(ok: bool, msg: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(msg.to_string()) }
}

fn planes(digests: &[RingElement], fmt: DigitFormat) -> Result<Vec<RingElement>, String> {
    let fit = fmt.offset == 0 || digests.iter().all(|v| digest_is_shippable(v, fmt));
    ensure(fit, "digest overflows its planes")?;
    Ok(digests.iter().flat_map(|v| split(v, fmt)).collect())
}

/// The challenged columns come from the root, so no opening can choose its own.
pub fn verify(
    cfg: &Config,
    m: &AjtaiMatrices,
    lift: &RingLift,
    root: &Digest,
    opening: &Opening,
) -> Result<(), String> {
    let cols = challenged(cfg, root).ok_or("root word out of range")?;
    verify_columns(m, lift, root, cfg.l(), &cols, opening)
}

/// `leaf_nodes` comes from the config, never the opening: it pins the path depth.
fn verify_columns(
    m: &AjtaiMatrices,
    lift: &RingLift,
    root: &Digest,
    leaf_nodes: usize,
    cols: &[usize],
    opening: &Opening,
) -> Result<(), String> {
    let shape = m.shape;
    let root = unpack(root, shape.a2).ok_or("root word out of range")?;
    ensure(leaf_nodes >= 4 && leaf_nodes.is_power_of_two(), "bad leaf count")?;
    ensure(cols.iter().all(|&c| c < leaf_nodes), "challenged column out of range")?;
    let opened = opening.paths.iter().map(|p| p.col);
    ensure(opened.eq(cols.iter().copied()), "opening does not cover the challenged columns")?;
    let depth = leaf_nodes.ilog2() as usize;
    for p in &opening.paths {
        ensure(p.column.len() == shape.rows, "leaf column has the wrong length")?;
        ensure(p.column.iter().all(|&v| v < Q), "leaf value out of range")?;
        ensure(p.siblings.len() == depth, "path has the wrong number of sibling levels")?;
        let x = lift.column_digits(&p.column);
        let mut d: Vec<RingElement> = (0..m.a0.height).map(|r| m.hash(1, r, &x)).collect();
        for (t, words) in p.siblings.iter().enumerate() {
            let level = FIRST_SIBLING_LEVEL + t;
            let fmt = shape.digits_at(level);
            ensure(words.len() == shape.level_rank(level), "sibling has the wrong rank")?;
            let s = words.iter().map(|w| unpack(w, fmt).ok_or("digest word out of range"));
            let s = s.collect::<Result<Vec<_>, _>>()?;
            let (left, right) = if (p.col >> t) & 1 == 0 { (&d, &s) } else { (&s, &d) };
            d = vec![m.hash(level + 1, 0, &[planes(left, fmt)?, planes(right, fmt)?].concat())];
        }
        ensure(d.len() == 1 && d[0] == root, "opening does not match the root")?;
    }
    Ok(())
}

impl Path {
    fn digests<'a>(&'a self, shape: &'a Shape) -> impl Iterator<Item = (DigitFormat, &'a Digest)> + 'a {
        let fmt = move |t: usize| shape.digits_at(FIRST_SIBLING_LEVEL + t);
        self.siblings.iter().enumerate().flat_map(move |(t, words)| words.iter().map(move |w| (fmt(t), w)))
    }
}

impl Opening {
    pub fn columns(&self) -> usize {
        self.paths.len()
    }

    pub fn siblings(&self) -> usize {
        self.paths.iter().map(|p| p.siblings.len()).sum()
    }

    pub fn leaf_bits(&self) -> usize {
        self.paths.iter().map(|p| p.column.len()).sum::<usize>() * (Q.ilog2() as usize + 1)
    }

    fn digests<'a>(&'a self, shape: &'a Shape) -> impl Iterator<Item = (DigitFormat, &'a Digest)> + 'a {
        self.paths.iter().flat_map(|p| p.digests(shape))
    }

    pub fn sibling_bits(&self, shape: &Shape) -> usize {
        self.digests(shape).flat_map(|(fmt, words)| words.iter().map(move |&w| word_bits(w, fmt))).sum()
    }

    pub fn size_in_bits(&self, shape: &Shape) -> usize {
        self.leaf_bits() + self.sibling_bits(shape)
    }

    /// Every value at `q_bits`, every slim word at `used` bits.
    pub fn naive_bits(&self, shape: &Shape) -> usize {
        let q_bits = Q.ilog2() as usize + 1;
        let width = |fmt: DigitFormat| if fmt.offset == 0 { q_bits } else { fmt.used };
        self.leaf_bits() + self.digests(shape).map(|(fmt, _)| DEGREE * width(fmt)).sum::<usize>()
    }

    /// Values only: the verifier re-derives every index from the challenged columns.
    pub fn to_bytes(&self, cfg: &Config) -> Vec<u8> {
        let (shape, depth, base) = (Shape::new(cfg), cfg.l_log() as usize, FIRST_SIBLING_LEVEL);
        let mut e = Encoder::default();
        [base, self.paths.len(), shape.rows, depth].into_iter().for_each(|n| e.len(n));
        for p in &self.paths {
            let ranks = (base..base + depth).map(|level| shape.level_rank(level));
            assert!(p.column.len() == shape.rows && p.siblings.iter().map(Vec::len).eq(ranks), "not a full path");
            e.residues(Role::Leaf, &p.column);
            p.digests(&shape).for_each(|(fmt, words)| e.digest(words, fmt));
        }
        e.finish()
    }

    /// Canonical: accepts exactly the images of `to_bytes` for the columns `cols`.
    pub fn from_bytes(cfg: &Config, cols: &[usize], bytes: &[u8]) -> Wire<Opening> {
        let (shape, depth, base) = (Shape::new(cfg), cfg.l_log() as usize, FIRST_SIBLING_LEVEL);
        wire::ensure(!cols.is_empty() && cols.iter().all(|&c| c < cfg.l()))?;
        let mut d = Decoder::new(bytes)?;
        for n in [base, cols.len(), shape.rows, depth] {
            d.expect(n)?;
        }
        let paths = cols
            .iter()
            .map(|&col| {
                let mut column = vec![0; shape.rows];
                d.residues(Role::Leaf, &mut column)?;
                let siblings = (base..base + depth)
                    .map(|level| (0..shape.level_rank(level)).map(|_| d.digest(shape.digits_at(level))).collect())
                    .collect::<Wire<_>>()?;
                Ok(Path { col, column, siblings })
            })
            .collect::<Wire<_>>()?;
        let opening = Opening { paths };
        wire::ensure(opening.to_bytes(cfg) == bytes)?;
        Ok(opening)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::tree::tests::{instance, small};

    const COLS: usize = 16;

    fn setup() -> (Config, AjtaiMatrices, Tree, RingLift) {
        rokoko::common::init_common();
        let cfg = small(3);
        assert_eq!(cfg.l(), COLS);
        let (m, tree) = instance(&cfg, 0x0FE);
        let lift = RingLift::new(&cfg);
        (cfg, m, tree, lift)
    }

    type Checked = Result<(), String>;
    type Cols = Vec<usize>;

    fn check(m: &AjtaiMatrices, lift: &RingLift, tree: &Tree, cols: &[usize], o: &Opening) -> Checked {
        verify_columns(m, lift, &tree.packed_root(), COLS, cols, o)
    }

    type Tamper = Box<dyn Fn(&mut Opening, &mut Vec<usize>)>;

    #[test]
    fn sampled_columns_open_and_verify() {
        let (cfg, m, tree, lift) = setup();
        let cols = sample_columns(tree.root(), cfg.required_paths(), COLS);
        let shipped = unpack(&tree.packed_root(), cfg.a2_digits()).unwrap();
        assert_eq!(cols, sample_columns(&shipped, cfg.required_paths(), COLS));
        assert!(cols.iter().all(|&c| c < COLS));
        let opening = tree.open(&lift, &cols);
        assert_eq!(check(&m, &lift, &tree, &cols, &opening), Ok(()));
        for cols in [vec![0, 1, 6, 9, 15, 15, 0], vec![0], vec![15], (0..COLS).collect()] {
            let opening = tree.open(&lift, &cols);
            assert_eq!(opening.columns(), cols.len());
            assert_eq!(opening.siblings(), cols.len() * COLS.ilog2() as usize);
            assert_eq!(check(&m, &lift, &tree, &cols, &opening), Ok(()), "{cols:?}");
        }
    }

    #[test]
    fn a_path_costs_its_data_one_fat_sibling_and_small_slim_ones() {
        let (cfg, _, tree, lift) = setup();
        let (shape, q_bits) = (tree.shape(), cfg.q_bits());
        let opening = tree.open(&lift, &[0]);
        assert_eq!(opening.leaf_bits(), cfg.rows * q_bits);
        assert_eq!(opening.paths[0].siblings[0].len(), 2);
        let slim = opening.sibling_bits(&shape) - 2 * DEGREE * q_bits;
        assert!(slim <= (2..=COLS.ilog2() as usize).map(|l| DEGREE * cfg.digits_at(l).used).sum());
        assert_eq!(opening.size_in_bits(&shape), opening.leaf_bits() + opening.sibling_bits(&shape));
    }

    fn rejected(tamper: impl Fn(&mut Opening, &mut Cols), msg: &str) {
        let (_, m, tree, lift) = setup();
        let mut cols = vec![0, 9];
        let mut opening = tree.open(&lift, &cols);
        tamper(&mut opening, &mut cols);
        let err = check(&m, &lift, &tree, &cols, &opening).unwrap_err();
        assert!(err.contains(msg), "expected {msg:?}, got {err:?}");
    }

    fn leaf(o: &mut Opening) -> &mut Vec<u64> {
        &mut o.paths[1].column
    }

    fn sib(o: &mut Opening, t: usize) -> &mut Vec<Digest> {
        &mut o.paths[0].siblings[t]
    }

    #[test]
    fn tampered_openings_are_rejected() {
        let cases: Vec<(Tamper, &str)> = vec![
            (Box::new(|o, _| leaf(o)[3] = (leaf(o)[3] + 1) % Q), "does not match the root"),
            (Box::new(|o, _| leaf(o)[3] = Q), "leaf value out of range"),
            (Box::new(|o, _| leaf(o).truncate(1)), "wrong length"),
            (Box::new(|o, _| sib(o, 1)[0][3] ^= 1), "does not match the root"),
            (Box::new(|o, _| sib(o, 1)[0][0] = Q), "digest word out of range"),
            (Box::new(|o, _| sib(o, 1).extend_from_within(..1)), "wrong rank"),
            (Box::new(|o, _| sib(o, 0)[1][5] ^= 2), "does not match the root"),
            (Box::new(|o, _| sib(o, 0)[1][5] = Q), "digest word out of range"),
            (Box::new(|o, _| { o.paths[0].siblings.pop(); }), "wrong number of sibling levels"),
            (Box::new(|o, _| o.paths[0].siblings.push(Vec::new())), "wrong number of sibling levels"),
            (Box::new(|_, cols| cols.push(12)), "does not cover"),
            (Box::new(|_, cols| cols.push(COLS)), "challenged column out of range"),
        ];
        for (tamper, msg) in cases {
            rejected(tamper, msg);
        }
    }

    #[test]
    fn only_the_columns_the_root_challenges_are_accepted() {
        let (cfg, m, tree, lift) = setup();
        let root = tree.packed_root();
        let honest = tree.open_sampled(&lift, cfg.required_paths());
        assert_eq!(verify(&cfg, &m, &lift, &root, &honest), Ok(()));
        let cols = sample_columns(tree.root(), cfg.required_paths(), COLS);
        let shifted: Vec<usize> = cols.iter().map(|c| (c + 1) % COLS).collect();
        let other = tree.open(&lift, &shifted);
        assert_eq!(verify_columns(&m, &lift, &root, COLS, &shifted, &other), Ok(()));
        let err = verify(&cfg, &m, &lift, &root, &other).unwrap_err();
        assert!(err.contains("does not cover"), "{err}");
    }

    #[test]
    fn a_wrong_root_is_rejected() {
        let (_, m, tree, lift) = setup();
        let opening = tree.open(&lift, &[3]);
        let mut root = tree.packed_root();
        root[7] ^= 1;
        let err = verify_columns(&m, &lift, &root, COLS, &[3], &opening).unwrap_err();
        assert!(err.contains("does not match the root"), "{err}");
    }

    #[test]
    fn openings_roundtrip_through_bytes() {
        let (cfg, m, tree, lift) = setup();
        let sampled = sample_columns(tree.root(), cfg.required_paths(), COLS);
        for cols in [sampled, vec![0], vec![15], vec![0, 1, 6, 9, 15, 15, 0], (0..COLS).collect()] {
            let opening = tree.open(&lift, &cols);
            let bytes = opening.to_bytes(&cfg);
            assert_eq!(Opening::from_bytes(&cfg, &cols, &bytes), Ok(opening), "{cols:?}");
            let shifted: Vec<usize> = cols.iter().map(|c| (c + 1) % COLS).collect();
            if let Ok(other) = Opening::from_bytes(&cfg, &shifted, &bytes) {
                assert!(check(&m, &lift, &tree, &shifted, &other).is_err());
            }
        }
    }

    #[test]
    fn slim_digests_cost_their_magnitude_and_leaves_their_width() {
        let (cfg, _, tree, lift) = setup();
        let opening = tree.open(&lift, &[0]);
        let bytes = opening.to_bytes(&cfg).len() * 8;
        assert!(bytes < opening.leaf_bits() + 1024 + opening.sibling_bits(&tree.shape()) * 11 / 10);
        let fat = 2 * DEGREE * cfg.q_bits();
        let slim = opening.naive_bits(&tree.shape()) - opening.leaf_bits() - fat;
        assert!(bytes < opening.leaf_bits() + fat + 1024 + slim * 9 / 10);
    }

    #[test]
    fn every_truncated_opening_is_rejected() {
        let (cfg, _, tree, lift) = setup();
        let opening = tree.open(&lift, &[3, 12]);
        let bytes = opening.to_bytes(&cfg);
        assert!((0..bytes.len()).all(|n| Opening::from_bytes(&cfg, &[3, 12], &bytes[..n]).is_err()));
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(Opening::from_bytes(&cfg, &[3, 12], &longer).is_err());
    }
}
