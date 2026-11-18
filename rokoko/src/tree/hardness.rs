//! Collision bits per matrix: `A0` in ℓ2 at `2β` (every coefficient of a column at the digit bound)
//! and at `2√C` (a column's norm group at the cap `C` the proof certifies). `A1`/`A2` digests never
//! wrap mod q, so their collisions are ℓ∞ SIS mod their primes, priced in linf_hardness.ipynb.

use rokoko::common::config::{DEGREE, MOD_Q as Q};
use rokoko::common::estimator::{estimate_sis_security, Norm, SISParameters};
use rokoko::common::ring_arithmetic::{Representation, RingElement};

use super::matrices::AjtaiMatrices;
use super::Tree;

fn bits(n: usize, m: usize, length_bound: f64) -> String {
    let (n, m, length_bound) = (n as u64, m as u64, length_bound.ceil() as u64);
    match estimate_sis_security(&SISParameters { n, m, q: Q, length_bound, norm: Norm::L2 }) {
        Ok(r) => format!("{} bits", r.secpar),
        Err(e) => format!("trivial ({e})"),
    }
}

fn magnitude(x: &RingElement) -> u64 {
    let mut c = x.clone();
    c.to_representation(Representation::Coefficients);
    c.v.iter().map(|&c| c.min(Q - c)).max().unwrap()
}

pub(super) fn report(m: &AjtaiMatrices, tree: &Tree, largest: u64) {
    let shape = m.shape;
    let (n0, m0) = (m.a0.height * DEGREE, m.a0.width * DEGREE);
    let beta = (m0 as f64).sqrt() * shape.digit_bound as f64;
    let group = (shape.norm_cap as f64).sqrt();
    println!(
        "hardness L1 A0 exact l2 n={n0} m={m0} q={Q} bound 2β = {:.0} \
         (β = {beta:.0}, digit bound per column): {}",
        2.0 * beta,
        bits(n0, m0, 2.0 * beta)
    );
    println!(
        "hardness L1 A0 group l2 n={n0} m={m0} q={Q} bound 2√C = {:.0} \
         (cap C = {} = worst {} / {:.2}, certified per 2^{} columns): {}",
        2.0 * group,
        shape.norm_cap,
        shape.group_bound,
        shape.group_bound as f64 / shape.norm_cap as f64,
        shape.group_log,
        bits(n0, m0, 2.0 * group)
    );
    println!(
        "hardness L1 A0 group realised: largest group norm {largest}, \
         largest/C = {:.4}, largest/worst = {:.4}",
        largest as f64 / shape.norm_cap as f64,
        largest as f64 / shape.group_bound as f64
    );
    for (name, rows, p) in [("A1", &m.a1, shape.primes.0), ("A2", &m.a2, shape.primes.1)] {
        println!("hardness {name} linf n={} m={} q={p} bound 1", rows.height * DEGREE, rows.width * DEGREE);
    }
    let top = tree.segments().len() - 1;
    for level in 2..=top + 1 {
        let digests = match level > top {
            true => vec![tree.root().clone()],
            false => (0..tree.layer(level).len() / shape.node_width(level)).flat_map(|i| tree.node_values(level, i)).collect(),
        };
        let (peak, used) = (digests.iter().map(magnitude).max().unwrap(), shape.digits_at(level).used);
        println!(
            "hardness L{level}{} largest digest {peak} = {:.3} × 2^{}, {used} planes",
            if level > top { " root" } else { "" },
            peak as f64 / (1u64 << (used - 1)) as f64,
            used - 1,
        );
    }
}
