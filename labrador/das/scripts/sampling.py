"""
Sampling parameters: for a data size, the client sampling cost of every
power-of-two number of Merkle leaves L = 2..max_leaves (default 4096), in
increasing L.

Rate-1/2 RS code, leaves of leaf_fe = 2·data_fe/L field elements, a
log2(L)-sibling path per leaf (D_SIB bits per sibling digest). The number
of samples Q per client for 2^-λ soundness (1D, from "Revisiting Secure DAS
in One and Two Dimensions", https://ethresear.ch/t/22762) is

    neps = floor(n_nodes · eps)
    Q    = ceil((log2 C(n_nodes, neps) + log2 C(L, L/2 − 1) + λ) / neps)

and the download is Q · (leaf_bits + path_bits). data_fe is rounded up to
a power of two; --data_mb assumes log2 q ≈ 38 bits per field element.

The codeword is a (g·N) × L table of RS[L, L/2] rows, and a leaf is one
column. g = leaf_fe/N is the number of ring elements per leaf (bench_das.c's
cfgs[] g); L with leaf_fe not a multiple of N are skipped.

    python3 scripts/sampling.py --data_mb 38 [--n_nodes 10000 --eps 0.01]
                                [--max_leaves 4096]
"""

import argparse
import math
from math import ceil, floor, log2
from typing import Optional


# ---------------------------------------------------------------------------
# Fixed protocol constants
# ---------------------------------------------------------------------------

Q_BITS = 38                 # default bits per field element  (LaBRADOR: q = 2^38-107)
N      = 256                # default ring degree  (LaBRADOR)
D_SIB  = 3 * N * Q_BITS     # sibling digest bits: 3 ring elements = 29,184
LAMBDA = 40                 # soundness bits


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

def log2_binom(a: int, b: int) -> float:
    """log2 of C(a, b) via lgamma, accurate for large arguments."""
    if b < 0 or b > a:
        return float('-inf')
    return (
        math.lgamma(a + 1) - math.lgamma(b + 1) - math.lgamma(a - b + 1)
    ) / math.log(2)


def min_samples(n_nodes: int, L: int, eps: float, lam: int = LAMBDA) -> int:
    """Samples Q per client for 2^-lam soundness (module docstring). The
    adversary reveals at most L/2 − 1 leaves, hence C(L, L/2 − 1)."""
    neps = floor(n_nodes * eps)
    if neps < 1:
        return int(1e9)
    num = log2_binom(n_nodes, neps) + log2_binom(L, L // 2 - 1) + lam
    return ceil(num / neps)


def evaluate(
    data_fe: int,
    L:       int,
    n_nodes: int,
    eps:     float,
    d_sib:   int = D_SIB,
    lam:     int = LAMBDA,
    q_bits:  int = Q_BITS,
) -> Optional[tuple]:
    """(Q, leaf_fe, leaf_kB, path_kB, total_kB) for one L, or None if L is
    not a power of two ≥ 2 dividing 2·data_fe."""
    ell = 2 * data_fe
    if L < 2 or (L & (L - 1)) != 0:
        return None
    if ell % L != 0:
        return None

    leaf_fe   = ell // L          # = g * n_rows
    Q         = min_samples(n_nodes, L, eps, lam)
    leaf_bits = leaf_fe * q_bits
    path_bits = int(log2(L)) * d_sib
    total_kB  = Q * (leaf_bits + path_bits) / 8 / 1024
    return Q, leaf_fe, leaf_bits / 8 / 1024, path_bits / 8 / 1024, total_kB


# ---------------------------------------------------------------------------
# Sweep
# ---------------------------------------------------------------------------

def sweep(
    data_fe:    int,
    n_nodes:    int,
    eps:        float,
    d_sib:      int = D_SIB,
    lam:        int = LAMBDA,
    q_bits:     int = Q_BITS,
    n_ring:     int = N,
    max_leaves: int = 4096,
) -> list[dict]:
    """Every power-of-two L from 2 to max_leaves whose leaf is a whole
    number of ring elements, in increasing L."""
    results = []
    L = 2
    while L <= min(max_leaves, 2 * data_fe):
        res = evaluate(data_fe, L, n_nodes, eps, d_sib, lam, q_bits)
        if res is not None:
            Q, leaf_fe, leaf_kB, path_kB, total_kB = res
            if leaf_fe % n_ring == 0:
                results.append({
                    "L":        L,
                    "leaf_fe":  leaf_fe,
                    "g":        leaf_fe // n_ring,
                    "Q":        Q,
                    "leaf_kB":  leaf_kB,
                    "path_kB":  path_kB,
                    "total_kB": total_kB,
                })
        L *= 2

    return results


# ---------------------------------------------------------------------------
# Pretty-print
# ---------------------------------------------------------------------------

def print_table(
    results:  list[dict],
    data_mb:  float,
    n_nodes:  int,
    eps:      float,
    d_sib:    int,
    q_bits:   int,
    n_ring:   int,
) -> None:
    print(
        f"\nData: {data_mb:.3f} MB  |  n_nodes={n_nodes}  eps={eps}"
        f"  lambda={LAMBDA}  q_bits={q_bits}  N={n_ring}  D_sib={d_sib} bits\n"
    )
    hdr = (
        f"{'L':>8} {'leaf_fe':>10} {'g':>7} {'Q':>5}"
        f" {'leaf kB':>9} {'path kB':>9} {'total kB':>10}"
    )
    print(hdr)
    print("-" * len(hdr))
    for r in results:
        print(
            f"{r['L']:8d} {r['leaf_fe']:10d} {r['g']:7d} {r['Q']:5d}"
            f" {r['leaf_kB']:9.1f} {r['path_kB']:9.1f} {r['total_kB']:10.1f}"
        )


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------

def main() -> None:
    parser = argparse.ArgumentParser(
        description="DAS sampling parameters for every power-of-two leaf count."
    )
    parser.add_argument(
        "--max_leaves", type=int, default=4096,
        help="Largest leaf count L to report, a power of two >= 2 (default: 4096)",
    )
    parser.add_argument(
        "--n_nodes", type=int, default=10_000,
        help="Number of network nodes (default: 10000)",
    )
    parser.add_argument(
        "--eps", type=float, default=0.01,
        help="Adversary fraction eps (default: 0.01)",
    )
    parser.add_argument(
        "--data_mb", type=float, default=16.0,
        help="Total data size in MB (default: 16)",
    )
    parser.add_argument(
        "--d_sib", type=int, default=D_SIB,
        help=f"Sibling digest size in bits (default: {D_SIB})",
    )
    parser.add_argument(
        "--q_bits", type=int, default=Q_BITS,
        help=f"Bits per field element, i.e. ceil(log2 q) (default: {Q_BITS}, LaBRADOR)",
    )
    parser.add_argument(
        "--n_ring", type=int, default=N,
        help=f"Ring degree N (default: {N})",
    )
    args = parser.parse_args()

    q_bits = args.q_bits
    n_ring = args.n_ring
    if args.max_leaves < 2 or args.max_leaves & (args.max_leaves - 1):
        parser.error(f"--max_leaves must be a power of two >= 2, got {args.max_leaves}")

    # Round up to a power of two so every power-of-two L divides 2·data_fe.
    data_fe_raw = math.ceil(args.data_mb * 1024 * 1024 * 8 / q_bits)
    if data_fe_raw < n_ring:
        parser.error(f"Data size too small: need at least {n_ring * q_bits / 8 / 1024 / 1024:.3f} MB")
    data_fe = 1 << (data_fe_raw - 1).bit_length()   # smallest power of two >= data_fe_raw

    results = sweep(
        data_fe    = data_fe,
        n_nodes    = args.n_nodes,
        eps        = args.eps,
        d_sib      = args.d_sib,
        lam        = LAMBDA,
        q_bits     = q_bits,
        n_ring     = n_ring,
        max_leaves = args.max_leaves,
    )

    if not results:
        print("No valid configurations found.")
        return

    actual_mb = data_fe * q_bits / 8 / 1024 / 1024
    print_table(results, actual_mb, args.n_nodes, args.eps, args.d_sib, q_bits, n_ring)


if __name__ == "__main__":
    main()
