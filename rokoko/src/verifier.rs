//! Config and package bytes in, accept or panic: public objects rebuilt here, then the package
//! decoded, the paths checked, then the proof.

use std::time::{Duration, Instant};

use crate::config::Config;
use crate::encode::ring_encode::RingLift;
use crate::package::Package;
use crate::proof::{self, VerifierSetup};
use crate::report::{timed, Stages};
use crate::tree::matrices::AjtaiMatrices;
use crate::tree::opening;

pub struct VerifierReport {
    pub ring: (usize, usize),
    pub setup: Duration,
    pub total: Duration,
    pub stages: Stages,
    pub package_bytes: usize,
}

pub fn run(cfg: &Config, bytes: &[u8]) -> VerifierReport {
    let t = Instant::now();
    let mut setup = VerifierSetup::new(cfg);
    let matrices = AjtaiMatrices::new(cfg);
    let lift = RingLift::new(cfg);
    let setup_time = t.elapsed();
    let total = Instant::now();
    let mut stages = Stages::new();
    let package = timed(&mut stages, "decode", || Package::from_bytes(cfg, setup.chain(), bytes).expect("malformed package"));
    timed(&mut stages, "verify paths", || {
        opening::verify(cfg, &matrices, &lift, &package.root, &package.opening).expect("sampled paths rejected")
    });
    timed(&mut stages, "verify proof", || proof::verify(cfg, &mut setup, &matrices, &package.root, &package.proof));
    let total = total.elapsed();
    VerifierReport { ring: lift.shape(), setup: setup_time, total, stages, package_bytes: bytes.len() }
}
