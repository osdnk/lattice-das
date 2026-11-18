use crate::config::Config;

pub fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E3779B97F4A7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

/// Row-major `rows × M` table, entries in `[0, q)`.
pub fn sample_data(cfg: &Config, seed: u64) -> Vec<u64> {
    let mut st = seed;
    (0..cfg.rows * cfg.m()).map(|_| splitmix(&mut st) % cfg.q).collect()
}
