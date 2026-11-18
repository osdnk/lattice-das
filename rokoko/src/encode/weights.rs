//! Random dual codewords of RS[L, M] on `0..L`: `h_i = v_i · f(i)`, `v_i = 1 / Π_{j≠i} (i - j)`,
//! `f(x) = Σ_{t < L-M} (ρx)^t = ((ρx)^{L-M} - 1) / (ρx - 1)`, `ρ ∈ F_{q^4}`, so `Σ_i h_i c_i = 0` on every codeword.

use incomplete_rexl::{inverse_mod, multiply_mod, pow_mod};
use rokoko::common::arithmetic::field_to_ring_element;
use rokoko::common::ring_arithmetic::FieldExtension;

use crate::config::Config;

pub struct WeightCtx {
    q: u64,
    e: u64,
    v: Vec<u64>,
    i_pow_e: Vec<u64>,
}

impl WeightCtx {
    pub fn new(cfg: &Config) -> Self {
        let (q, l, m) = (cfg.q, cfg.l(), cfg.m());
        let mut inv_fact = vec![1u64; l];
        let fact = (1..l).fold(1u64, |f, k| multiply_mod(f, k as u64, q));
        inv_fact[l - 1] = inverse_mod(fact, q);
        for k in (1..l).rev() {
            inv_fact[k - 1] = multiply_mod(inv_fact[k], k as u64, q);
        }
        let v = (0..l)
            .map(|i| {
                let x = multiply_mod(inv_fact[i], inv_fact[l - 1 - i], q);
                if (l - 1 - i) & 1 == 1 { q - x } else { x }
            })
            .collect();
        let e = (l - m) as u64;
        let i_pow_e = (0..l as u64).map(|i| pow_mod(i, e, q)).collect();
        WeightCtx { q, e, v, i_pow_e }
    }

    pub fn len(&self) -> usize {
        self.v.len()
    }

    pub fn fold(&self, rho: &FieldExtension) -> Vec<FieldExtension> {
        let (q, e, n) = (self.q, self.e, self.len());
        let scale = |x: &FieldExtension, s: u64| FieldExtension { coeffs: x.coeffs.map(|c| multiply_mod(c, s, q)) };
        let (zero, one) = (FieldExtension::from_base(0), FieldExtension::from_base(1));
        let mut den = Vec::with_capacity(n);
        let mut x = FieldExtension::from_base(q - 1);
        for _ in 0..n {
            den.push(x);
            x += rho;
        }
        let degenerate: Vec<usize> = (0..n).filter(|&i| den[i] == zero).collect();
        degenerate.iter().for_each(|&i| den[i] = one);
        batch_inverse(&mut den);
        let rho_e = power(*rho, e);
        let mut h: Vec<FieldExtension> = (0..n)
            .map(|i| {
                let mut num = scale(&rho_e, self.i_pow_e[i]);
                num -= &one;
                scale(&(num * den[i]), self.v[i])
            })
            .collect();
        degenerate.iter().for_each(|&i| h[i] = FieldExtension::from_base(multiply_mod(self.v[i], e, q)));
        h
    }
}

fn power(mut x: FieldExtension, mut n: u64) -> FieldExtension {
    let mut acc = FieldExtension::from_base(1);
    while n > 0 {
        if n & 1 == 1 {
            acc *= &x;
        }
        x = x * x;
        n >>= 1;
    }
    acc
}

fn batch_inverse(a: &mut [FieldExtension]) {
    let mut prefix = Vec::with_capacity(a.len() + 1);
    prefix.push(FieldExtension::from_base(1));
    for &x in a.iter() {
        prefix.push(*prefix.last().unwrap() * x);
    }
    let mut acc = field_to_ring_element(prefix.last().unwrap()).inverse().slot_zero();
    for i in (0..a.len()).rev() {
        let x = a[i];
        a[i] = acc * prefix[i];
        acc *= &x;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::rs_encode::RsCode;
    use crate::sampler::{sample_data, splitmix};

    fn config(m_log: u32) -> Config {
        Config { m_log, rows: 4, ..Config::default() }
    }

    fn random(cfg: &Config, mut seed: u64) -> FieldExtension {
        FieldExtension { coeffs: std::array::from_fn(|_| splitmix(&mut seed) % cfg.q) }
    }

    fn naive(cfg: &Config, rho: FieldExtension) -> Vec<FieldExtension> {
        let (q, l, m) = (cfg.q, cfg.l(), cfg.m());
        (0..l as u64)
            .map(|i| {
                let prod = (0..l as u64).filter(|&j| j != i).fold(1, |p, j| multiply_mod(p, (i + q - j) % q, q));
                let base = rho * FieldExtension::from_base(i);
                let (mut sum, mut term) = (FieldExtension::from_base(0), FieldExtension::from_base(1));
                for _ in 0..l - m {
                    sum += &term;
                    term *= &base;
                }
                sum * FieldExtension::from_base(inverse_mod(prod, q))
            })
            .collect()
    }

    fn dot(h: &[FieldExtension], x: &[u64]) -> FieldExtension {
        h.iter().zip(x).fold(FieldExtension::from_base(0), |a, (&h, &x)| a + h * FieldExtension::from_base(x))
    }

    #[test]
    fn fold_matches_naive() {
        let (a, b) = (config(5), config(6));
        for (cfg, rho) in [(&a, FieldExtension::from_base(1234567)), (&b, random(&b, 99991))] {
            assert_eq!(WeightCtx::new(cfg).fold(&rho), naive(cfg, rho));
        }
    }

    #[test]
    fn fold_takes_the_limit_where_rho_i_is_one() {
        let cfg = config(5);
        let rho = FieldExtension::from_base(inverse_mod(7, cfg.q));
        assert_eq!(WeightCtx::new(&cfg).fold(&rho), naive(&cfg, rho));
    }

    #[test]
    fn fold_is_a_dual_codeword() {
        for cfg in [config(7), config(6)] {
            let (q, l, m) = (cfg.q, cfg.l(), cfg.m());
            let h = WeightCtx::new(&cfg).fold(&random(&cfg, 0xD0E5));
            let monomial = |t: u64| (0..l as u64).map(|i| pow_mod(i, t, q)).collect::<Vec<_>>();
            let zero = FieldExtension::from_base(0);
            (0..m as u64).for_each(|t| assert_eq!(dot(&h, &monomial(t)), zero, "t = {t}"));
            assert_ne!(dot(&h, &monomial(m as u64)), zero);
        }
    }

    #[test]
    fn fold_annihilates_encoded_rows() {
        let cfg = config(8);
        let cw = RsCode::new(&cfg).encode_table(&sample_data(&cfg, 0xFEED), cfg.rows);
        let h = WeightCtx::new(&cfg).fold(&random(&cfg, 0xABCDEF));
        let zero = FieldExtension::from_base(0);
        for row in cw.chunks(cfg.l()) {
            assert_eq!(dot(&h, row), zero);
        }
        let mut bad = cw[..cfg.l()].to_vec();
        bad[3] = (bad[3] + 1) % cfg.q;
        assert_ne!(dot(&h, &bad), zero);
    }
}
