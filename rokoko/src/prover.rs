//! Data to package: sample, encode, lift, build the tree, open the challenged paths, commit, prove.

use std::time::{Duration, Instant};

use crate::config::Config;
use crate::das::Traffic;
use crate::encode::ring_encode::RingLift;
use crate::encode::rs_encode::RsCode;
use crate::package::Package;
use crate::proof::{self, ProverSetup};
use crate::report::{timed, Stages};
use crate::sampler::sample_data;
use crate::tree::matrices::AjtaiMatrices;
use crate::tree::{dissemination, Leaves, Tree};

pub struct ProverReport {
    pub ring: (usize, usize),
    pub setup: Duration,
    pub total: Duration,
    pub stages: Stages,
    pub package_bytes: usize,
    pub traffic: Traffic,
}

pub fn run(cfg: &Config, seed: u64) -> (Vec<u8>, ProverReport) {
    let t = Instant::now();
    let mut setup = ProverSetup::new(cfg);
    let matrices = AjtaiMatrices::new(cfg);
    let setup_time = t.elapsed();
    let data = sample_data(cfg, seed);
    let total = Instant::now();
    let mut stages = Stages::new();
    let cw = timed(&mut stages, "encode", || RsCode::new(cfg).encode_table(&data, cfg.rows));
    drop(data);
    let (lift, leaves) = timed(&mut stages, "lift", || {
        let lift = RingLift::new(cfg);
        let leaves = Leaves::lift(&lift, &cw, proof::witness_len(&setup));
        (lift, leaves)
    });
    drop(cw);
    let ring = lift.shape();
    let merkle = timed(&mut stages, "tree", || Tree::build(&matrices, leaves));
    let (opening, root) = timed(&mut stages, "open", || (merkle.open_sampled(&lift, cfg.required_paths()), merkle.packed_root()));
    let paths = timed(&mut stages, "open all", || {
        dissemination::paths_bytes(cfg, &dissemination::open_all(cfg, &merkle, &lift))
    });
    let committed = timed(&mut stages, "commit", || proof::commit(&setup, merkle));
    let proof = timed(&mut stages, "prove", || proof::prove(cfg, &mut setup, &matrices, &committed));
    let bytes = timed(&mut stages, "encode package", || Package { root, opening, proof }.to_bytes(cfg));
    let total = total.elapsed();
    let sections = Package::sections(&bytes).expect("the package frames itself");
    let [commit, sample, proof] = sections.map(|s| s.len() as u64);
    let traffic = Traffic { commit, proof, sample, paths, ..Traffic::new(cfg) };
    let report = ProverReport { ring, setup: setup_time, total, stages, package_bytes: bytes.len(), traffic };
    (bytes, report)
}
