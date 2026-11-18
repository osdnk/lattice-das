//! The Merkle tree's well-formedness on rokoko: one committed witness, one batched claim set
//! (tree consistency, RS membership, leaf-group norms, trace binariness), then the commitment chain,
//! all on one continuous transcript.

pub mod binariness;
pub mod instantiation;
pub mod layout;
pub mod membership;
pub mod norm;
pub mod tree_claims;

use rokoko::common::config::DEGREE;
use rokoko::common::hash::HashWrapper;
use rokoko::common::ring_arithmetic::RingElement;
use rokoko::protocol::commitment::CommitmentWithAux;
use rokoko::protocol::config::{SumcheckConfig, SumcheckRoundProof};
use rokoko::protocol::crs::{VerifierCRS, CRS};
use rokoko::protocol::parties::{commiter, prover::prover_round, verifier::verifier_round};
use rokoko::protocol::snark::{prove_claims, verify_claims, ChainInputs, Claim, ClaimsProof, Region};
use rokoko::protocol::sumchecks::builder::init_sumcheck;
use rokoko::protocol::sumchecks::builder_verifier::init_verifier;
use rokoko::protocol::sumchecks::context::SumcheckContext;
use rokoko::protocol::sumchecks::context_verifier::VerifierSumcheckContext;
use rokoko::protocol::wire::{from_bytes_for as chain_from_bytes, initial_from_bytes_for as claims_from_bytes};
use rokoko::protocol::wire::{initial_to_bytes as wire_claims, to_bytes as wire_chain};

use crate::config::Config;
use crate::encode::weights::WeightCtx;
use crate::group_norm::{Draw, GroupNorm};
use crate::tree::digits::unpack;
use crate::tree::matrices::AjtaiMatrices;
use crate::tree::opening::Digest;
use crate::tree::Tree;
use crate::wire::{self, Decoder, Encoder, Role, Wire};
use binariness::{binariness_claim, binariness_value, check_binariness, trace_regions};
use layout::{layer_segments, Witness};
use membership::membership_claim;
use norm::leaf_norms;
use tree_claims::tree_claims;

/// The prover's public, statement-independent preprocessing, built from the config alone.
pub struct ProverSetup {
    chain: SumcheckConfig,
    crs: CRS,
    ctx: SumcheckContext,
    weights: WeightCtx,
}

impl ProverSetup {
    pub fn new(cfg: &Config) -> Self {
        rokoko::common::init_common();
        let chain = instantiation::chain(cfg);
        let crs = CRS::gen_prover_crs(&chain);
        let ctx = init_sumcheck(&crs, &chain);
        ProverSetup { chain, crs, ctx, weights: WeightCtx::new(cfg) }
    }
}

/// The verifier's counterpart, derived independently from the same config.
pub struct VerifierSetup {
    chain: SumcheckConfig,
    crs: VerifierCRS,
    ctx: VerifierSumcheckContext,
    weights: WeightCtx,
}

impl VerifierSetup {
    pub fn new(cfg: &Config) -> Self {
        rokoko::common::init_common();
        let chain = instantiation::chain(cfg);
        let crs = CRS::gen_verifier_crs(&chain);
        let ctx = init_verifier(&crs, &chain);
        VerifierSetup { chain, crs, ctx, weights: WeightCtx::new(cfg) }
    }

    pub fn chain(&self) -> &SumcheckConfig {
        &self.chain
    }
}

fn len(chain: &SumcheckConfig) -> usize {
    chain.witness_height * chain.witness_width
}

pub struct Committed {
    witness: Witness,
    root: RingElement,
    commitment: CommitmentWithAux,
    rc_commitment: Vec<RingElement>,
}

/// The claim values a proof ships besides rokoko's parts.
#[derive(Clone, Debug, PartialEq)]
struct Values {
    norms: Vec<RingElement>,
    binariness: RingElement,
}

pub struct Proof {
    rc_commitment: Vec<RingElement>,
    claims_proof: ClaimsProof,
    chain_proof: SumcheckRoundProof,
    values: Values,
}

impl Proof {
    /// Ring elements at their full `q_bits` width; rokoko's parts in its own compact measure.
    #[cfg(test)]
    pub fn size_in_bits(&self, cfg: &Config) -> usize {
        use rokoko::common::config::DEGREE;
        use rokoko::protocol::config::SizeableProof;
        let full = self.rc_commitment.len() + self.values.norms.len() + 1;
        full * DEGREE * cfg.q_bits() + self.claims_proof.size_in_bits() + self.chain_proof.size_in_bits()
    }

    /// Our ring elements, then rokoko's claims proof and chain in its own wire format.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut e = Encoder::default();
        e.ring_slice(Role::Commitment, &self.rc_commitment);
        e.ring_slice(Role::Norm, &self.values.norms);
        e.ring(Role::Binariness, &self.values.binariness);
        wire::frame([&e.finish(), &wire_claims(&self.claims_proof), &wire_chain(&self.chain_proof)])
    }

    /// Canonical: accepts exactly the images of `to_bytes`; rokoko's parts are bounded by `chain`.
    pub fn from_bytes(cfg: &Config, chain: &SumcheckConfig, bytes: &[u8]) -> Wire<Proof> {
        let [ours, claims, chain_bytes] = wire::sections(bytes)?;
        let mut d = Decoder::new(ours)?;
        let proof = Proof {
            rc_commitment: d.ring_slice(Role::Commitment)?,
            values: Values {
                norms: d.ring_slice(Role::Norm)?,
                binariness: d.ring(Role::Binariness)?,
            },
            claims_proof: claims_from_bytes((chain.witness_height, chain.witness_width), claims)?,
            chain_proof: chain_from_bytes(chain, chain_bytes)?,
        };
        wire::ensure(proof.values.norms.len() == cfg.norm_reps && proof.to_bytes() == bytes)?;
        Ok(proof)
    }
}

/// The length of the committed vector, which the lift and the tree write in place.
pub fn witness_len(setup: &ProverSetup) -> usize {
    len(&setup.chain)
}

/// rokoko keeps the tree's i16 form for the chain's projection.
pub fn commit(setup: &ProverSetup, tree: Tree) -> Committed {
    let root = tree.root().clone();
    let (height, width) = (setup.chain.witness_height, setup.chain.witness_width);
    let live = tree.extent().div_ceil(height);
    let (mut witness, witness_i16) = tree.into_witness(height, width);
    debug_assert!(witness.matrix.data[live * height..].iter().all(|x| x.v == [0; DEGREE]));
    witness.matrix.used_cols = live;
    let (mut commitment, rc_commitment) = commiter::commit(&setup.crs, &setup.chain, &witness.matrix);
    witness.matrix.used_cols = width;
    commitment.witness_i16 = Some(witness_i16);
    Committed { witness, root, commitment, rc_commitment }
}

enum Party<'a> {
    /// The committed vector, from which the prover computes every value.
    Prover(&'a Witness),
    /// The values a proof shipped.
    Verifier(&'a Values),
}

/// The claims over `segments` and the `norms` slack of an `n`-element witness, their values, and
/// the group-norm draw.
#[allow(clippy::too_many_arguments)]
fn claim_batch(
    cfg: &Config,
    m: &AjtaiMatrices,
    weights: &WeightCtx,
    root: &RingElement,
    segments: &[Region],
    norms: &GroupNorm,
    party: Party,
    n: usize,
    hw: &mut HashWrapper,
) -> (Values, Draw, Vec<Claim>) {
    let leaves = norms.data();
    let trace = trace_regions(leaves, norms.slack(), n);
    let mut claims = tree_claims(m, root, segments, hw);
    claims.push(membership_claim(cfg, weights, leaves, hw));
    let draw = norms.draw(hw);
    let (norm_values, binariness) = match party {
        Party::Prover(w) => (norms.values(&w.matrix.data, &draw), binariness_value(&w.matrix.data, &trace)),
        Party::Verifier(v) => (v.norms.clone(), v.binariness.clone()),
    };
    claims.push(norms.claim(&draw, &norm_values, hw));
    claims.push(binariness_claim(&trace, binariness.clone()));
    (Values { norms: norm_values, binariness }, draw, claims)
}

pub fn prove(cfg: &Config, setup: &mut ProverSetup, m: &AjtaiMatrices, c: &Committed) -> Proof {
    let (w, n) = (&c.witness, len(&setup.chain));
    let norms = leaf_norms(&m.shape, cfg.l(), n);
    let mut hw = HashWrapper::new();
    hw.update_with_ring_element_slice(&c.rc_commitment);
    let party = Party::Prover(w);
    let (values, _, claims) = claim_batch(cfg, m, &setup.weights, &c.root, &w.segments, &norms, party, n, &mut hw);
    let (claims_proof, inputs) = prove_claims(&w.matrix, &claims, &mut hw);
    let (chain_proof, _) = prover_round(
        &setup.crs,
        &setup.chain,
        &c.commitment,
        &w.matrix,
        &inputs.evaluation_points_inner,
        &inputs.evaluation_points_outer,
        &mut setup.ctx,
        false,
        Some(hw),
        None,
    );
    Proof { rc_commitment: c.rc_commitment.clone(), claims_proof, chain_proof, values }
}

/// Panics unless the proof shows a well-formed tree under `root` whose leaves are RS codewords.
pub fn verify(cfg: &Config, setup: &mut VerifierSetup, m: &AjtaiMatrices, root: &Digest, proof: &Proof) {
    let shape = (setup.chain.witness_height, setup.chain.witness_width);
    let (inputs, hw) = verify_batch(cfg, &setup.weights, m, root, shape, proof);
    verifier_round(
        &setup.crs,
        &setup.chain,
        &proof.rc_commitment,
        &proof.chain_proof,
        &inputs.evaluation_points_inner,
        &inputs.evaluation_points_outer,
        &inputs.claims,
        &mut setup.ctx,
        Some(hw),
        None,
    );
    #[cfg(feature = "calibration")]
    rokoko::common::norms::calibration::print_table();
}

/// Everything but the chain, over a `shape` witness.
fn verify_batch(
    cfg: &Config,
    weights: &WeightCtx,
    m: &AjtaiMatrices,
    root: &Digest,
    shape: (usize, usize),
    proof: &Proof,
) -> (ChainInputs, HashWrapper) {
    let root = unpack(root, m.shape.a2).expect("the root is not a shippable digest");
    let n = shape.0 * shape.1;
    let values = &proof.values;
    let segments = layer_segments(&m.shape, cfg.l(), n);
    let norms = leaf_norms(&m.shape, cfg.l(), n);
    let mut hw = HashWrapper::new();
    hw.update_with_ring_element_slice(&proof.rc_commitment);
    let party = Party::Verifier(values);
    let (_, draw, claims) = claim_batch(cfg, m, weights, &root, &segments, &norms, party, n, &mut hw);
    let inputs = verify_claims(shape, &claims, &proof.claims_proof, &mut hw);
    draw.check(&values.norms);
    check_binariness(&values.binariness);
    (inputs, hw)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::encode::ring_encode::RingLift;
    use crate::encode::rs_encode::RsCode;
    use crate::sampler::sample_data;
    use crate::tree::Leaves;
    use layout::place_witness;
    use rokoko::common::ring_arithmetic::Representation;
    use rokoko::protocol::wire::WireError;

    pub const TINY: (usize, usize) = (64, 64);

    /// `blocks = 16`, `2^(m_log + 1)` leaf columns.
    pub fn small(m_log: u32) -> Config {
        let cfg = Config { rows: 256, m_log, ..Config::default() };
        cfg.validate();
        cfg
    }

    pub fn instance(m_log: u32, seed: u64) -> (Config, AjtaiMatrices, Tree) {
        let cfg = small(m_log);
        instance_from(&cfg, RsCode::new(&cfg).encode_table(&sample_data(&cfg, seed), cfg.rows))
    }

    /// Built in a `TINY` witness.
    pub fn instance_from(cfg: &Config, cw: Vec<u64>) -> (Config, AjtaiMatrices, Tree) {
        let m = AjtaiMatrices::new(cfg);
        let tree = Tree::build(&m, Leaves::lift(&RingLift::new(cfg), &cw, TINY.0 * TINY.1));
        (cfg.clone(), m, tree)
    }

    /// Production absorbs the commitment first, so claim tests start from a non-empty transcript.
    pub fn prefixed() -> HashWrapper {
        let mut hw = HashWrapper::new();
        hw.update_with_ring_element_slice(&crate::tree::matrices::public_row(0xC0FFEE, 4));
        hw
    }

    pub fn bump(x: &mut RingElement) {
        *x += &RingElement::constant(1, Representation::IncompleteNTT);
    }

    pub fn set_coefficient(x: &mut RingElement, i: usize, v: u64) {
        x.to_representation(Representation::Coefficients);
        x.v[i] = v;
        x.to_representation(Representation::IncompleteNTT);
    }

    pub fn flip_bit(x: &mut RingElement, i: usize) {
        let mut c = x.clone();
        c.to_representation(Representation::Coefficients);
        assert!(c.v[i] < 2, "not a bit plane");
        set_coefficient(x, i, 1 - c.v[i]);
    }

    fn batch_proof(cfg: &Config, m: &AjtaiMatrices, root: &RingElement, w: &Witness) -> (Values, ClaimsProof, HashWrapper) {
        let n = w.matrix.data.len();
        let norms = leaf_norms(&m.shape, cfg.l(), n);
        let mut hw = prefixed();
        let party = Party::Prover(w);
        let (values, _, claims) = claim_batch(cfg, m, &WeightCtx::new(cfg), root, &w.segments, &norms, party, n, &mut hw);
        assert_eq!(claims.len(), w.segments.len() + 3);
        let (proof, _) = prove_claims(&w.matrix, &claims, &mut hw);
        (values, proof, hw)
    }

    fn batch_verify(cfg: &Config, m: &AjtaiMatrices, root: &RingElement, shape: (usize, usize), v: &Values, proof: &ClaimsProof) -> HashWrapper {
        let n = shape.0 * shape.1;
        let (segments, norms) = (layer_segments(&m.shape, cfg.l(), n), leaf_norms(&m.shape, cfg.l(), n));
        let mut hw = prefixed();
        let (_, draw, claims) = claim_batch(cfg, m, &WeightCtx::new(cfg), root, &segments, &norms, Party::Verifier(v), n, &mut hw);
        verify_claims(shape, &claims, proof, &mut hw);
        draw.check(&v.norms);
        check_binariness(&v.binariness);
        hw
    }

    fn roundtrip(cfg: &Config, m: &AjtaiMatrices, root: &RingElement, w: &Witness, tamper: impl Fn(&mut Values)) {
        let (mut values, proof, mut hw) = batch_proof(cfg, m, root, w);
        tamper(&mut values);
        let mut hv = batch_verify(cfg, m, root, (w.matrix.height, w.matrix.width), &values, &proof);
        assert_eq!(hw.sample_u64(), hv.sample_u64(), "transcripts diverged");
    }

    fn tiny(seed: u64) -> (Config, AjtaiMatrices, Tree, Witness) {
        let (cfg, m, tree) = instance(3, seed);
        let w = place_witness(&tree, TINY.0, TINY.1);
        (cfg, m, tree, w)
    }

    #[test]
    fn the_commitment_of_the_live_columns_is_the_whole_one() {
        use rokoko::protocol::commitment::commit_basic;
        rokoko::common::init_common();
        let crs = CRS::gen_crs(TINY.0 * TINY.1, 3);
        let mut skipped_any = false;
        let trees = [2, 3].into_iter().flat_map(|m_log| {
            let cfg = small(m_log);
            [instance(m_log, 0x7A1).2, instance_from(&cfg, vec![0; cfg.rows * cfg.l()]).2].map(|t| (m_log, t))
        });
        for (m_log, tree) in trees {
            let live = tree.extent().div_ceil(TINY.0);
            skipped_any |= live < TINY.1;
            let zero = RingElement::zero(Representation::IncompleteNTT);
            let slack = tree.slack();
            assert!(tree.witness()[slack.range()].iter().any(|x| *x != zero), "m_log {m_log}");
            assert!(slack.start() + slack.len() <= live * TINY.0, "m_log {m_log}");
            assert!(tree.witness()[live * TINY.0..].iter().all(|x| *x == zero), "m_log {m_log}");
            assert!(tree.witness_i16()[live * TINY.0..].iter().all(|x| x.0 == [0; DEGREE]), "m_log {m_log}");
            let (mut w, _) = tree.into_witness(TINY.0, TINY.1);
            let whole = commit_basic(&crs, &w.matrix, 3).data;
            w.matrix.used_cols = live;
            assert_eq!(whole, commit_basic(&crs, &w.matrix, 3).data, "m_log {m_log}");
        }
        assert!(skipped_any, "no tree leaves a zero column to skip");
    }

    fn levels(c: &rokoko::protocol::commitment::RecursiveCommitmentWithAux) -> Vec<(Vec<RingElement>, Vec<RingElement>)> {
        let mut out = vec![(c.committed_data.clone(), c.commitment.clone())];
        out.extend(c.next.iter().flat_map(|n| levels(n)));
        out
    }

    #[test]
    #[ignore]
    fn data_50_commitment_of_the_live_columns_is_the_whole_one() {
        let cfg = Config::data_50();
        let setup = ProverSetup::new(&cfg);
        let (m, lift) = (AjtaiMatrices::new(&cfg), RingLift::new(&cfg));
        let cw = RsCode::new(&cfg).encode_table(&sample_data(&cfg, 0x5EED), cfg.rows);
        let tree = Tree::build(&m, Leaves::lift(&lift, &cw, witness_len(&setup)));
        let (height, width) = (setup.chain.witness_height, setup.chain.witness_width);
        let live = tree.extent().div_ceil(height);
        eprintln!("{} columns of {width} are live", live);
        let (mut w, _) = tree.into_witness(height, width);
        let whole = commiter::commit(&setup.crs, &setup.chain, &w.matrix);
        w.matrix.used_cols = live;
        let cut = commiter::commit(&setup.crs, &setup.chain, &w.matrix);
        assert_eq!(whole.1, cut.1);
        assert_eq!(levels(&whole.0.rc_commitment_with_aux), levels(&cut.0.rc_commitment_with_aux));
    }

    #[test]
    fn the_full_batch_roundtrips() {
        rokoko::common::init_common();
        let (cfg, m, tree, w) = tiny(0xF1);
        roundtrip(&cfg, &m, tree.root(), &w, |_| {});
    }

    #[test]
    #[should_panic(expected = "round claim mismatch")]
    fn a_tampered_norm_value_is_rejected() {
        rokoko::common::init_common();
        let (cfg, m, tree, w) = tiny(0xF2);
        roundtrip(&cfg, &m, tree.root(), &w, |v| bump(&mut v.norms[1]));
    }

    #[test]
    #[should_panic(expected = "round claim mismatch")]
    fn a_tampered_binariness_value_is_rejected() {
        rokoko::common::init_common();
        let (cfg, m, tree, w) = tiny(0xF3);
        roundtrip(&cfg, &m, tree.root(), &w, |v| bump(&mut v.binariness));
    }

    /// A constant codeword whose symbols have every digit at `-64` but the top one at `1`.
    fn hot(cfg: &Config) -> Vec<u64> {
        let v = (1 << 49) - (0..7).map(|d| 64u64 << (7 * d)).sum::<u64>();
        RsCode::new(cfg).encode_table(&vec![v; cfg.rows * cfg.m()], cfg.rows)
    }

    #[test]
    #[should_panic(expected = "largest leaf group norm exceeds the cap: data is not random-looking")]
    fn the_prover_refuses_a_largest_group_over_the_cap() {
        rokoko::common::init_common();
        let cfg = small(3);
        instance_from(&cfg, hot(&cfg));
    }

    #[test]
    #[should_panic(expected = "group norm repetition 0")]
    fn a_proof_whose_largest_group_is_over_the_cap_is_rejected() {
        rokoko::common::init_common();
        let cfg = small(3);
        let lax = Config { norm_cap_div: 1, ..cfg.clone() };
        let (_, m, tree) = instance_from(&lax, hot(&lax));
        let norms = leaf_norms(&m.shape, cfg.l(), TINY.0 * TINY.1);
        assert!(norms.norms(tree.layer(0)).into_iter().max().unwrap() > cfg.norm_cap());
        let w = place_witness(&tree, TINY.0, TINY.1);
        let (values, proof, _) = batch_proof(&lax, &m, tree.root(), &w);
        batch_verify(&cfg, &AjtaiMatrices::new(&cfg), tree.root(), TINY, &values, &proof);
    }

    #[test]
    #[should_panic(expected = "round claim mismatch")]
    fn a_value_moved_between_claims_is_rejected() {
        rokoko::common::init_common();
        let (cfg, m, tree, w) = tiny(0xF7);
        let mut x = RingElement::zero(Representation::IncompleteNTT);
        set_coefficient(&mut x, 1, 1);
        roundtrip(&cfg, &m, tree.root(), &w, |v| {
            v.norms[0] += &x;
            v.binariness -= &x;
        });
    }

    #[test]
    #[should_panic(expected = "group norm repetition 0")]
    fn a_wrong_slack_passes_every_claim_but_the_group_check() {
        rokoko::common::init_common();
        let (cfg, m, tree, mut w) = tiny(0xFA);
        let slack = leaf_norms(&m.shape, cfg.l(), TINY.0 * TINY.1).slack();
        bump(&mut w.matrix.data[slack.start() + 3]);
        roundtrip(&cfg, &m, tree.root(), &w, |_| {});
    }

    #[test]
    #[should_panic(expected = "round claim mismatch")]
    fn a_flipped_trace_bit_is_rejected() {
        rokoko::common::init_common();
        let (cfg, m, tree, mut w) = tiny(0xF4);
        flip_bit(&mut w.matrix.data[w.segments[2].start() + 1], 3);
        roundtrip(&cfg, &m, tree.root(), &w, |_| {});
    }

    #[test]
    #[should_panic(expected = "round claim mismatch")]
    fn a_wrong_root_is_rejected() {
        rokoko::common::init_common();
        let (cfg, m, tree, w) = tiny(0xF5);
        let mut root = tree.root().clone();
        bump(&mut root);
        roundtrip(&cfg, &m, &root, &w, |_| {});
    }

    #[test]
    #[should_panic(expected = "round claim mismatch")]
    fn a_tree_over_a_non_codeword_is_rejected() {
        rokoko::common::init_common();
        let cfg = small(3);
        let mut cw = RsCode::new(&cfg).encode_table(&sample_data(&cfg, 0xF6), cfg.rows);
        cw[5 * cfg.l() + 2] = (cw[5 * cfg.l() + 2] + 1) % cfg.q;
        let (cfg, m, tree) = instance_from(&cfg, cw);
        let w = place_witness(&tree, TINY.0, TINY.1);
        roundtrip(&cfg, &m, tree.root(), &w, |_| {});
    }

    #[test]
    fn verify_rebuilds_the_prover_segments() {
        rokoko::common::init_common();
        let (cfg, m, tree, w) = tiny(0xF8);
        assert_eq!(w.segments, layer_segments(&m.shape, cfg.l(), TINY.0 * TINY.1));
        assert_eq!(tree.layers().len(), w.segments.len());
    }

    /// The chain only runs at `2^22`: tiny proofs carry this fixed stand-in of its first level.
    pub fn stand_in_chain() -> SumcheckRoundProof {
        use rokoko::common::config::{MOD_Q as Q, SLOT_DEGREE};
        use rokoko::common::ring_arithmetic::FieldExtension;
        use rokoko::protocol::config::NextRoundCommitment;
        use rokoko::protocol::sumcheck_utils::polynomial::Polynomial;
        let row = crate::tree::matrices::public_row;
        let short = |bound: u64| {
            let mut x = RingElement::new(Representation::Coefficients);
            x.v.iter_mut().enumerate().for_each(|(i, c)| *c = (i as u64 * 7919 % (2 * bound) + Q - bound) % Q);
            x.to_representation(Representation::IncompleteNTT);
            x
        };
        let poly = |k: usize| {
            let (mut p, r) = (Polynomial::<FieldExtension>::new(k), row(10 + k as u64, 1));
            (0..k).for_each(|i| p.coefficients[i] = FieldExtension { coeffs: std::array::from_fn(|j| r[0].v[SLOT_DEGREE * i + j]) });
            p
        };
        SumcheckRoundProof {
            polys: (2..=3).map(poly).collect(),
            claim_over_witness: row(1, 1).remove(0),
            claim_over_witness_conjugate: row(2, 1).remove(0),
            norm_claim: short(1 << 28),
            most_inner_norm_claim: short(1 << 19),
            projection_norm_claim: Some(short(1 << 24)),
            rc_opening_inner: row(3, 2),
            rc_coarse_projection_inner: Some(row(4, 1)),
            rc_fine_projection_inner: None,
            constant_term_claims: None,
            next_round_commitment: Some(NextRoundCommitment::Recursive(row(5, 3))),
            next: None,
        }
    }

    /// The tiny proofs decode within data_50's allowance.
    pub fn decoding_chain() -> SumcheckConfig {
        instantiation::chain(&Config::data_50())
    }

    /// A real claims proof over a `TINY` witness; `rc_commitment` is the row `prefixed` absorbs.
    pub fn tiny_proof(seed: u64) -> (Config, AjtaiMatrices, Tree, Proof) {
        let (cfg, m, tree, w) = tiny(seed);
        let (values, claims_proof, _) = batch_proof(&cfg, &m, tree.root(), &w);
        let rc_commitment = crate::tree::matrices::public_row(0xC0FFEE, 4);
        let proof = Proof { rc_commitment, claims_proof, chain_proof: stand_in_chain(), values };
        (cfg, m, tree, proof)
    }

    /// `verify` at the `TINY` shape, with the stand-in in place of the chain.
    pub fn tiny_accepts(cfg: &Config, m: &AjtaiMatrices, root: &Digest, proof: &Proof) -> bool {
        let batch = || verify_batch(cfg, &WeightCtx::new(cfg), m, root, TINY, proof);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(batch)).is_ok()
            && wire_chain(&proof.chain_proof) == wire_chain(&stand_in_chain())
    }

    pub fn same(a: &Proof, b: &Proof) -> bool {
        (&a.rc_commitment, &a.values) == (&b.rc_commitment, &b.values)
            && wire_claims(&a.claims_proof) == wire_claims(&b.claims_proof)
            && wire_chain(&a.chain_proof) == wire_chain(&b.chain_proof)
    }

    #[test]
    fn proofs_roundtrip_through_bytes_and_verify() {
        rokoko::common::init_common();
        let chain = decoding_chain();
        let (cfg, m, tree, proof) = tiny_proof(0xF9);
        let root = tree.packed_root();
        let bytes = proof.to_bytes();
        let back = Proof::from_bytes(&cfg, &chain, &bytes).unwrap();
        assert!(same(&proof, &back));
        assert!(tiny_accepts(&cfg, &m, &root, &back));
        assert!((0..bytes.len()).all(|n| Proof::from_bytes(&cfg, &chain, &bytes[..n]).is_err()));
        let other = Config { norm_reps: 2, ..cfg.clone() };
        assert_eq!(Proof::from_bytes(&other, &chain, &bytes).err(), Some(WireError::Malformed));
    }

    /// Every coefficient the proof carries, at `q_bits` each.
    pub fn naive_bits(proof: &Proof, cfg: &Config) -> usize {
        use rokoko::common::config::{DEGREE, SLOT_DEGREE};
        use rokoko::common::ring_arithmetic::FieldExtension;
        use rokoko::protocol::config::{NextRoundCommitment, RoundProof};
        use rokoko::protocol::sumcheck_utils::polynomial::Polynomial;
        fn ring<'a>(els: impl IntoIterator<Item = &'a RingElement>) -> usize {
            els.into_iter().count() * DEGREE
        }
        fn polys(ps: &[Polynomial<FieldExtension>]) -> usize {
            ps.iter().map(|p| SLOT_DEGREE * p.num_coefficients).sum()
        }
        fn commitment(c: &Option<NextRoundCommitment>) -> usize {
            match c {
                None => 0,
                Some(NextRoundCommitment::Recursive(v)) => ring(v),
                Some(NextRoundCommitment::Simple(m)) => ring(&m.data),
            }
        }
        fn round(p: Option<&RoundProof>) -> usize {
            match p {
                None => 0,
                Some(RoundProof::Sumcheck(s)) => sumcheck(s),
                Some(RoundProof::Simple(s)) => {
                    ring(&s.folded_witness.data) + ring(&s.projection_image_ct.data) + ring(&s.batched_projection_image.data) + ring(&s.opening_rhs.data)
                }
                Some(RoundProof::Intermediate(i)) => {
                    ring(&i.opening_rhs.data) + polys(&i.polys) + 3 * DEGREE + commitment(&i.next_round_commitment)
                        + ring(&i.projection_image_ct.data) + ring(&i.batched_projection_image.data) + round(i.next.as_deref())
                }
            }
        }
        fn sumcheck(s: &SumcheckRoundProof) -> usize {
            let fine = s.rc_fine_projection_inner.iter().flat_map(|(a, b)| a.iter().chain(b));
            polys(&s.polys) + 4 * DEGREE + ring(&s.projection_norm_claim) + ring(&s.rc_opening_inner)
                + ring(s.rc_coarse_projection_inner.iter().flatten()) + ring(fine) + ring(s.constant_term_claims.iter().flatten())
                + commitment(&s.next_round_commitment) + round(s.next.as_deref())
        }
        let claims = &proof.claims_proof;
        let v = &proof.values;
        let ours = ring(&proof.rc_commitment) + ring(&v.norms) + DEGREE;
        let coefficients = ours + polys(&claims.polys) + ring([&claims.witness_eval]) + ring(&claims.conj_witness_eval) + sumcheck(&proof.chain_proof);
        coefficients * cfg.q_bits()
    }
}
