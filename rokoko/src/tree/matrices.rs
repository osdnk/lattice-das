//! `A0` uniform mod q, `A1`/`A2` uniform mod their primes and centred, each row its own stream.

use rokoko::common::config::MOD_Q as Q;
use rokoko::common::hash::HashWrapper;
use rokoko::common::matrix::HorizontallyAlignedMatrix;
use rokoko::common::ring_arithmetic::{incomplete_ntt_dot_into, Representation, RingElement};

use super::Shape;
use crate::config::{Config, DigitFormat};

pub type Rows = HorizontallyAlignedMatrix<RingElement>;

const DOMAIN: u64 = 0x414a544149;

pub struct AjtaiMatrices {
    pub shape: Shape,
    pub a0: Rows,
    pub a1: Rows,
    pub a2: Rows,
}

impl AjtaiMatrices {
    pub fn new(cfg: &Config) -> Self {
        let shape = Shape::new(cfg);
        let a0 = vec![public_row(0, shape.blocks), public_row(3, shape.blocks)];
        let a1 = small_row(4, 4 * shape.a0.stride, cfg.a1_prime);
        let a2 = small_row(2, 2 * shape.a2.stride, cfg.a2_prime);
        AjtaiMatrices { shape, a0: stacked(a0), a1: stacked(vec![a1]), a2: stacked(vec![a2]) }
    }

    /// The matrix that makes layer `level`; `A2` also makes the root.
    pub fn at(&self, level: usize) -> &Rows {
        match level {
            0 => panic!("the leaf layer is not hashed"),
            1 => &self.a0,
            2 => &self.a1,
            _ => &self.a2,
        }
    }

    /// Row `r` of `at(level)` on `x`, skipping the planes of `x` that its format keeps zero.
    pub fn hash(&self, level: usize, r: usize, x: &[RingElement]) -> RingElement {
        let row = self.at(level).row(r);
        if level == 1 { hash_node(row, x) } else { hash_live(row, x, self.shape.digits_at(level - 1)) }
    }
}

fn stacked(rows: Vec<Vec<RingElement>>) -> Rows {
    let (height, width) = (rows.len(), rows[0].len());
    assert!(rows.iter().all(|r| r.len() == width), "hash rows disagree on arity");
    Rows { data: rows.concat(), width, height }
}

fn stream(tag: u64) -> HashWrapper {
    let mut hw = HashWrapper::new();
    hw.update_with_u64(DOMAIN);
    hw.update_with_u64(tag);
    hw
}

pub fn public_row(tag: u64, len: usize) -> Vec<RingElement> {
    let mut hw = stream(tag);
    (0..len)
        .map(|_| {
            let mut x = RingElement::zero(Representation::IncompleteNTT);
            hw.sample_ring_element_into(&mut x);
            x
        })
        .collect()
}

pub fn small_row(tag: u64, len: usize, p: u64) -> Vec<RingElement> {
    let (mask, half) = (p.next_power_of_two() - 1, p / 2);
    let mut hw = stream(tag);
    (0..len)
        .map(|_| {
            let mut x = RingElement::all(0, Representation::Coefficients);
            for c in x.v.iter_mut() {
                let u = std::iter::repeat_with(|| hw.sample_u64() & mask).find(|&u| u < p).unwrap();
                *c = (u + Q - half) % Q;
            }
            x.to_representation(Representation::IncompleteNTT);
            x
        })
        .collect()
}

/// `⟨row, x⟩`; the arity is part of the hash domain.
pub fn hash_node(row: &[RingElement], x: &[RingElement]) -> RingElement {
    assert_eq!(row.len(), x.len(), "hash input length does not match the row");
    let mut out = RingElement::zero(Representation::IncompleteNTT);
    incomplete_ntt_dot_into(&mut out, row, 1, x, 1, row.len());
    out
}

pub fn hash_live(row: &[RingElement], x: &[RingElement], fmt: DigitFormat) -> RingElement {
    assert_eq!(row.len(), x.len(), "hash input length does not match the row");
    let mut out = RingElement::zero(Representation::IncompleteNTT);
    for (a, x) in row.chunks_exact(fmt.stride).zip(x.chunks_exact(fmt.stride)) {
        incomplete_ntt_dot_into(&mut out, a, 1, x, 1, fmt.used);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::digits::split;

    fn products(row: &[RingElement], x: &[RingElement]) -> RingElement {
        let mut out = RingElement::zero(Representation::IncompleteNTT);
        let mut t = RingElement::zero(Representation::IncompleteNTT);
        for (a, xi) in row.iter().zip(x) {
            t *= (a, xi);
            out += &t;
        }
        out
    }

    #[test]
    fn long_dots_of_extreme_residues_are_exact() {
        use rokoko::common::config::DEGREE;
        use rokoko::common::ring_arithmetic::incomplete_ntt_dot_many_into;
        rokoko::common::init_common();
        let top = RingElement { v: [Q - 1; DEGREE], representation: Representation::IncompleteNTT };
        let draw = |n: usize| -> Vec<RingElement> {
            (0..n).map(|i| if i % 3 == 0 { RingElement::random(Representation::IncompleteNTT) } else { top.clone() }).collect()
        };
        for count in [1, 255, 256, 257, 1023, 1024, 1025, 2100] {
            let (row, x) = (draw(count), draw(count));
            assert_eq!(hash_node(&row, &x), products(&row, &x), "{count}");
            let mut acc = top.clone();
            incomplete_ntt_dot_into(&mut acc, &row, 1, &x, 1, count);
            assert_eq!(acc, &products(&row, &x) + &top, "{count}");
            let rows = draw(2 * count);
            let mut two = vec![RingElement::zero(Representation::IncompleteNTT); 2];
            incomplete_ntt_dot_many_into(&mut two, &x, 1, &rows, 2, count);
            for (o, out) in two.iter().enumerate() {
                let row: Vec<RingElement> = rows.iter().skip(o).step_by(2).cloned().collect();
                assert_eq!(*out, products(&row, &x), "{count} output {o}");
            }
        }
    }

    #[test]
    fn hashes_are_the_sums_of_ring_products() {
        rokoko::common::init_common();
        let m = AjtaiMatrices::new(&Config::default());
        let random = |n: usize| (0..n).map(|_| RingElement::random(Representation::IncompleteNTT)).collect::<Vec<_>>();
        for r in 0..m.a0.height {
            let x = random(m.a0.width);
            assert_eq!(hash_node(m.a0.row(r), &x), products(m.a0.row(r), &x));
            assert_eq!(m.hash(1, r, &x), products(m.a0.row(r), &x));
        }
        for level in [2, 3] {
            let fmt = m.shape.digits_at(level - 1);
            let digest = |i: u64| match fmt.offset {
                0 => RingElement::random(Representation::IncompleteNTT),
                _ => small_row(9 + i, 1, 3).pop().unwrap(),
            };
            let x: Vec<RingElement> = (0..m.at(level).width / fmt.stride).flat_map(|i| split(&digest(i as u64), fmt)).collect();
            let row = m.at(level).row(0);
            assert_eq!(m.hash(level, 0, &x), products(row, &x), "level {level}");
            assert_eq!(hash_node(row, &x), products(row, &x), "level {level}");
        }
    }
}
