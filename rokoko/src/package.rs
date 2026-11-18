//! Everything that crosses from the prover to the verifier, and its bytes: a version byte, then
//! root, opening and proof, each behind its u32 length and decodable alone.

use rokoko::protocol::config::SumcheckConfig;

use crate::config::{Config, SECURITY_BITS};
use crate::proof::Proof;
use crate::tree::opening::{challenged, Digest, Opening};
use crate::wire::{self, Decoder, Encoder, Wire, WireError};

const VERSION: u8 = 1;
const MAGIC: [u8; 8] = *b"AJTAIMK\x01";

pub struct Package {
    pub root: Digest,
    pub opening: Opening,
    pub proof: Proof,
}

pub fn root_to_bytes(cfg: &Config, root: &Digest) -> Vec<u8> {
    let mut e = Encoder::default();
    e.digest(root, cfg.a2_digits());
    e.finish()
}

pub fn root_from_bytes(cfg: &Config, bytes: &[u8]) -> Wire<Digest> {
    let root = Decoder::new(bytes)?.digest(cfg.a2_digits())?;
    wire::ensure(root_to_bytes(cfg, &root) == bytes)?;
    Ok(root)
}

impl Package {
    pub fn to_bytes(&self, cfg: &Config) -> Vec<u8> {
        let (root, opening, proof) = (root_to_bytes(cfg, &self.root), self.opening.to_bytes(cfg), self.proof.to_bytes());
        [&[VERSION][..], &wire::frame([&root, &opening, &proof])].concat()
    }

    pub fn sections(bytes: &[u8]) -> Wire<[&[u8]; 3]> {
        let (&version, rest) = bytes.split_first().ok_or(WireError::Truncated)?;
        wire::ensure(version == VERSION)?;
        wire::sections(rest)
    }

    /// The opening decodes against the columns the decoded root challenges.
    pub fn from_bytes(cfg: &Config, chain: &SumcheckConfig, bytes: &[u8]) -> Wire<Package> {
        let [root, opening, proof] = Self::sections(bytes)?;
        let root = root_from_bytes(cfg, root)?;
        let cols = challenged(cfg, &root).ok_or(WireError::Malformed)?;
        Ok(Package { root, opening: Opening::from_bytes(cfg, &cols, opening)?, proof: Proof::from_bytes(cfg, chain, proof)? })
    }
}

/// Magic, security bits, the config name behind its length byte, then the package.
pub fn save(path: &str, cfg: &Config, package: &[u8]) -> usize {
    let file = [&MAGIC[..], &[SECURITY_BITS, cfg.name.len() as u8], cfg.name.as_bytes(), package].concat();
    std::fs::write(path, &file).unwrap_or_else(|e| panic!("cannot write {path}: {e}"));
    file.len()
}

pub fn load(path: &str) -> (Config, Vec<u8>) {
    let file = std::fs::read(path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
    let Some(([.., bits, len], rest)) = file.split_first_chunk::<10>().filter(|(h, _)| h[..8] == MAGIC) else {
        panic!("{path} is not an ajtai-merkle package file");
    };
    assert!(*bits == SECURITY_BITS, "{path} was proved at {bits}-bit security, this binary is built for {SECURITY_BITS}-bit");
    let (name, package) = rest.split_at_checked(*len as usize).expect("truncated config name");
    (Config::named(&String::from_utf8_lossy(name)), package.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::ring_encode::RingLift;
    use crate::proof::tests::{decoding_chain, naive_bits, same, tiny_accepts, tiny_proof};
    use crate::sampler::splitmix;
    use crate::tree::matrices::AjtaiMatrices;
    use crate::tree::{opening, Shape};

    fn small_package() -> (Config, AjtaiMatrices, RingLift, Package) {
        rokoko::common::init_common();
        let (cfg, m, tree, proof) = tiny_proof(0xB17E);
        let lift = RingLift::new(&cfg);
        let opening = tree.open_sampled(&lift, cfg.required_paths());
        (cfg, m, lift, Package { root: tree.packed_root(), opening, proof })
    }

    fn accepts(cfg: &Config, m: &AjtaiMatrices, lift: &RingLift, p: &Package) -> bool {
        opening::verify(cfg, m, lift, &p.root, &p.opening).is_ok() && tiny_accepts(cfg, m, &p.root, &p.proof)
    }

    #[test]
    fn packages_roundtrip_and_verify_from_bytes() {
        let chain = decoding_chain();
        let (cfg, m, lift, package) = small_package();
        assert!(package.opening.siblings() > 0);
        let bytes = package.to_bytes(&cfg);
        let back = Package::from_bytes(&cfg, &chain, &bytes).unwrap();
        assert_eq!((back.root, &back.opening), (package.root, &package.opening));
        assert!(same(&back.proof, &package.proof));
        assert!(accepts(&cfg, &m, &lift, &back));
    }

    #[test]
    fn every_truncated_package_is_rejected() {
        let (cfg, _, _, package) = small_package();
        let (bytes, chain) = (package.to_bytes(&cfg), decoding_chain());
        assert!((0..bytes.len()).all(|n| Package::from_bytes(&cfg, &chain, &bytes[..n]).is_err()));
        let [root, ..] = Package::sections(&bytes).unwrap();
        assert!((0..root.len()).all(|n| root_from_bytes(&cfg, &root[..n]).is_err()));
    }

    #[test]
    fn flipped_bytes_are_rejected_by_the_decoder_or_the_verifier() {
        let quiet = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let (mut st, chain) = (0xF11B, decoding_chain());
        let (cfg, m, lift, package) = small_package();
        let bytes = package.to_bytes(&cfg);
        let [root, opening, proof] = Package::sections(&bytes).unwrap().map(<[u8]>::len);
        let starts = [0, 13, 13 + root, 13 + root + opening, bytes.len()];
        assert_eq!(starts[3] + proof, bytes.len());
        let (mut decoded, mut rejected) = (0, 0);
        for s in 0..4 {
            for _ in 0..40 {
                let mut flipped = bytes.clone();
                let at = starts[s] + splitmix(&mut st) as usize % (starts[s + 1] - starts[s]);
                flipped[at] ^= 1 + (splitmix(&mut st) % 255) as u8;
                if let Ok(p) = Package::from_bytes(&cfg, &chain, &flipped) {
                    decoded += 1;
                    rejected += !accepts(&cfg, &m, &lift, &p) as usize;
                }
            }
        }
        assert_eq!(decoded, rejected);
        assert!(decoded > 0, "no flip survived decoding, so the verifier was never exercised");
        std::panic::set_hook(quiet);
    }

    /// The table in the report; one full data_50 run, ~24 GB.
    #[test]
    #[ignore]
    fn data_50_sizes() {
        let cfg = Config::data_50();
        let (bytes, prover) = crate::prover::run(&cfg, 0x5EED);
        let p = Package::from_bytes(&cfg, &crate::proof::instantiation::chain(&cfg), &bytes).unwrap();
        let [root, opening, proof] = Package::sections(&bytes).unwrap().map(<[u8]>::len);
        let [ours, claims, chain] = wire::sections::<3>(Package::sections(&bytes).unwrap()[2]).unwrap().map(<[u8]>::len);
        let shape = Shape::new(&cfg);
        let slim = |w: &u64| crate::tree::digits::word_bits(*w, cfg.a2_digits());
        let kb = |bits: usize| bits as f64 / 8.0 / 1024.0;
        let rows = [
            ("root", 8 * root, p.root.iter().map(slim).sum(), p.root.len() * cfg.a2_digits().used),
            ("opening", 8 * opening, p.opening.size_in_bits(&shape), p.opening.naive_bits(&shape)),
            ("proof", 8 * proof, p.proof.size_in_bits(&cfg), naive_bits(&p.proof, &cfg)),
        ];
        println!("section: actual KB / size_in_bits KB / naive fixed-width KB");
        for (name, actual, model, naive) in rows {
            println!("{name}: {:.1} / {:.1} / {:.1}", kb(actual), kb(model), kb(naive));
        }
        let sum = |i: usize| rows.iter().map(|r| [r.1, r.2, r.3][i]).sum::<usize>();
        println!("package: {:.1} / {:.1} / {:.1}", kb(8 * bytes.len()), kb(sum(1)), kb(sum(2)));
        println!("proof sections: ours {ours} B, claims {claims} B, chain {chain} B");
        println!("{} columns, {} sibling nodes", p.opening.columns(), p.opening.siblings());
        drop(p);
        let verifier = crate::verifier::run(&cfg, &bytes);
        println!("{}", crate::report::Report { cfg: &cfg, prover, verifier });
    }
}
