//! LeanDA's full-DAS throughput, with the builder's per-column Merkle paths counted:
//! `T_b = T_prove + (D_codeword + D_commit + D_proof + D_paths) / B_up`,
//! `T_v = T_verify + (D_commit + D_proof + D_sample) / B_down`, throughput `D_payload / (T_b + T_v)`.

use std::time::Duration;

use crate::config::Config;

pub const MIB: f64 = (1u64 << 20) as f64;

/// Bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Traffic {
    pub payload: u64,
    pub codeword: u64,
    pub commit: u64,
    pub proof: u64,
    pub sample: u64,
    pub paths: u64,
}

impl Traffic {
    pub fn new(cfg: &Config) -> Self {
        Traffic { payload: cfg.data_bits() / 8, codeword: cfg.codeword_bytes(), ..Traffic::default() }
    }

    pub fn upload(&self) -> u64 {
        self.codeword + self.commit + self.proof + self.paths
    }

    pub fn download(&self) -> u64 {
        self.commit + self.proof + self.sample
    }
}

pub fn bytes_per_second(mbps: f64) -> f64 {
    mbps * 1e6 / 8.0
}

pub fn full_das_seconds(t: &Traffic, prover: Duration, verifier: Duration, up_mbps: f64, down_mbps: f64) -> f64 {
    let wire = t.upload() as f64 / bytes_per_second(up_mbps) + t.download() as f64 / bytes_per_second(down_mbps);
    prover.as_secs_f64() + verifier.as_secs_f64() + wire
}

/// MiB/s.
pub fn full_das_throughput(t: &Traffic, prover: Duration, verifier: Duration, up_mbps: f64, down_mbps: f64) -> f64 {
    t.payload as f64 / MIB / full_das_seconds(t, prover, verifier, up_mbps, down_mbps)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KIB: u64 = 1024;

    fn leanda() -> (Traffic, Duration, Duration) {
        let payload = 8680 * KIB;
        let t = Traffic { payload, codeword: 2 * payload, proof: 388760, sample: 339110, ..Traffic::default() };
        (t, Duration::from_secs_f64(10.623), Duration::from_secs_f64(0.186))
    }

    #[test]
    fn matches_leanda_by_hand() {
        let (t, p, v) = leanda();
        let kib_s = |mbps| full_das_throughput(&t, p, v, mbps, mbps) * KIB as f64;
        assert!((kib_s(50.0) - 627.53).abs() < 0.01, "{}", kib_s(50.0));
        assert!((kib_s(100.0) - 704.52).abs() < 0.01, "{}", kib_s(100.0));
    }

    #[test]
    fn bandwidth_helps_and_paths_hurt() {
        let (t, p, v) = leanda();
        let at = |t: &Traffic, up, down| full_das_throughput(t, p, v, up, down);
        let mbps = [1.0, 12.5, 50.0, 100.0, 1e3, 1e6];
        assert!(mbps.windows(2).all(|w| at(&t, w[0], 50.0) < at(&t, w[1], 50.0)));
        assert!(mbps.windows(2).all(|w| at(&t, 200.0, w[0]) < at(&t, 200.0, w[1])));
        let compute_bound = t.payload as f64 / MIB / (p + v).as_secs_f64();
        assert!(at(&t, 1e12, 1e12) < compute_bound && compute_bound - at(&t, 1e12, 1e12) < 1e-6);
        let paths = [0, 1, KIB, KIB << 10, KIB << 20];
        let with = |paths| at(&Traffic { paths, ..t }, 200.0, 50.0);
        assert!(paths.windows(2).all(|w| with(w[0]) > with(w[1])));
    }

    #[test]
    fn traffic_from_config() {
        let cfg = Config::data_50();
        let t = Traffic::new(&cfg);
        assert_eq!((t.payload, t.codeword), (50 << 20, 100 << 20));
        assert_eq!((t.upload(), t.download()), (100 << 20, 0));
    }
}
