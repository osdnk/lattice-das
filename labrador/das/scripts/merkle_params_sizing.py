"""
Largest normsq_req the proof may certify per witness while the Ajtai hash
stays ≥ 128-bit binding (ℓ₂-SIS, lattice-estimator: min of ADPS16, BDGL16,
MATZOV). A fast BDGL16-based estimate gives the search a head start.

Two openings s₁ ≠ s₂ of one digest give an SIS solution x = s₁ − s₂:
  leaf      A0 ∈ R_q^{3 × k·g}:  beta = 2·sqrt(normsq_req)
  internal  A  ∈ R_q^{3 × 24}:   beta = 2·sqrt(2·normsq_req)  (two siblings)
The column count is far past what an attack uses, so the leaf bound does
not depend on g.

Results: leaf <= 306488617168850 (2^48.12), internal <= 153244308584425 (2^47.12).

--wcom checks the leaf commitment's middle layer B_w (das.h, das_wcom_build)
at the certified digest bound: B_w ∈ R_q^{5 × 12n} over the n inner-digit
vectors t̂_i, each certified to DIGEST_NORMSQ_REQ, so two openings differ by
beta = 2·sqrt(n·DIGEST_NORMSQ_REQ). Its inner layer A_w has the leaf hash's
shape and bound, which the default mode already checks.

    python3 scripts/merkle_params_sizing.py [--internal]
    python3 scripts/merkle_params_sizing.py --normsq-req 304204627573060
    python3 scripts/merkle_params_sizing.py --wcom [--n-leaves 64 128 ...]

Needs `sage` on PATH and ../lattice-estimator next to this repo.
"""

import argparse
import math
import os
import subprocess
import sys
import tempfile

_HERE          = os.path.dirname(os.path.abspath(__file__))
_ESTIMATOR_DIR = os.path.join(_HERE, "..", "..", "lattice-estimator")

Q            = (1 << 38) - 107   # LaBRADOR modulus
N            = 256               # ring degree
N_HAT_0      = 3                 # digest size in ring elements
DECOMP_INT_K = 4                 # base-1024 digits per digest coefficient
SEC_TARGET   = 128

# beta_SIS² = factor · normsq_req
LEAF_BETA_SQ_FACTOR     = 4
INTERNAL_BETA_SQ_FACTOR = 8
INTERNAL_COLS           = 2 * N_HAT_0 * DECOMP_INT_K   # = 24 ring elements

# leaf commitment middle layer (das.h: DAS_WCOM_RANK, DAS_HASH_DIG)
WCOM_RANK               = 5
WCOM_DIG                = N_HAT_0 * DECOMP_INT_K       # = 12 polys per t̂_i
DIGEST_NORMSQ_REQ       = 153244308584425              # das_setup.h
WCOM_N_LEAVES           = [64, 128, 256, 512, 1024]    # bench_das configs


# ── Fast estimator (BDGL16 sieve cost, used only as a starting point) ─────────

def _gsahermite(bs: int) -> float:
    return (bs / (2*math.pi*math.e) * (math.pi*bs)**(1/bs))**(1/(2*bs-2))


def sis_bits_fast(n_hat: int, norm: float) -> float | None:
    """BDGL16 bits for SIS with n_hat·N rows and norm bound `norm`, at the
    lattice dimension d maximising h = (norm · q^{-n_hat·N/d})^{1/d}.
    None if the instance is unconstrained."""
    if norm >= Q:
        return None
    m_out  = n_hat * N
    logq   = math.log(Q)
    log_b  = math.log(norm)
    if log_b <= 0:
        return None
    d_star = int(m_out * logq / log_b)
    best_h, best_d = 0.0, 0
    for d in range(max(m_out + 1, d_star - 3000), d_star + 3001, 5):
        h = math.exp((log_b - m_out * logq / d) / d)
        if h > best_h:
            best_h, best_d = h, d
    if best_h == 0:
        return None
    bkz_bs = next((bs for bs in range(50, 1500) if _gsahermite(bs) <= best_h), None)
    if bkz_bs is None or bkz_bs > best_d:
        return None
    return bkz_bs * math.log2(math.sqrt(1.5))   # BDGLcost(bkz_bs)


def max_beta_sq_fast(n_hat: int) -> int:
    """Largest beta² with sis_bits_fast(n_hat, sqrt(beta²)) >= SEC_TARGET."""
    def secure(beta_sq: int) -> bool:
        return (sis_bits_fast(n_hat, math.sqrt(beta_sq)) or 0.0) >= SEC_TARGET

    hi = Q
    while secure(hi):
        hi *= 2
    lo = hi // 2
    while not secure(lo):
        lo //= 2
        if lo < 2:
            sys.exit(f"n_hat={n_hat} does not reach {SEC_TARGET} bits at any norm")
    while hi - lo > 1:
        mid = (lo + hi) // 2
        lo, hi = (mid, hi) if secure(mid) else (lo, mid)
    return lo


# ── Lattice-estimator ─────────────────────────────────────────────────────────

def sis_bits_sage(n_hat: int, m_cols: int, beta_sq: int) -> dict[str, float]:
    """Bits per cost model for SIS with n_hat·N rows, m_cols·N columns and
    ℓ₂ bound sqrt(beta_sq). Exits if Sage fails."""
    m_out = n_hat * N
    script = f"""
import sys
sys.path.insert(0, "{_ESTIMATOR_DIR}")
from estimator import SIS
from estimator.reduction import RC
from sage.all import oo, log
params = SIS.Parameters(n={m_out}, q={Q}, length_bound={math.sqrt(beta_sq):.6f},
                        m={m_out + m_cols * N}, norm=2)
for name, model in [("ADPS16", RC.ADPS16), ("BDGL16", RC.BDGL16), ("MATZOV", RC.MATZOV)]:
    res = SIS.lattice(params, red_cost_model=model)
    bits = float(log(res["rop"], 2)) if res.get("rop", oo) != oo else float("inf")
    print(f"{{name}}={{bits:.2f}}")
"""
    with tempfile.NamedTemporaryFile(mode="w", suffix=".sage", delete=False) as f:
        f.write(script)
        fname = f.name
    try:
        r = subprocess.run(["sage", fname], capture_output=True, text=True, timeout=300)
    except (OSError, subprocess.TimeoutExpired) as e:
        sys.exit(f"lattice-estimator failed: {e}")
    finally:
        os.unlink(fname)
    results = {}
    for line in r.stdout.splitlines():
        name, sep, val = line.partition("=")
        if sep:
            results[name.strip()] = float(val)
    if r.returncode != 0 or not results:
        sys.exit(f"lattice-estimator failed:\n{r.stderr}")
    return results


def report(n_hat: int, m_cols: int, factor: int, normsq_req: int) -> float:
    """Print and return the lattice-estimator bits at normsq_req."""
    res  = sis_bits_sage(n_hat, m_cols, factor * normsq_req)
    bits = min(res.values())
    details = ", ".join(f"{name}={res[name]:.2f}" for name in sorted(res))
    print(f"  normsq_req={normsq_req}  (2^{math.log2(normsq_req):.4f}): "
          f"{bits:.2f} bits ({details})  {'✓' if bits >= SEC_TARGET else '✗'}")
    return bits


def max_normsq(n_hat: int, m_cols: int, factor: int) -> int:
    """Largest normsq_req with ≥ SEC_TARGET bits at beta² = factor·normsq_req,
    bracketed around the fast-estimator seed, then bisected."""
    def secure(nsq: int) -> bool:
        return report(n_hat, m_cols, factor, nsq) >= SEC_TARGET

    start = max_beta_sq_fast(n_hat) // factor
    print(f"Fast-estimator seed: normsq_req = {start}  (2^{math.log2(start):.4f})")
    lo, hi = start // 2, start
    while not secure(lo):
        hi, lo = lo, lo // 2
    while secure(hi):
        lo, hi = hi, hi * 2
    while hi - lo > 1:
        mid = (lo + hi) // 2
        lo, hi = (mid, hi) if secure(mid) else (lo, mid)
    return lo


# ── CLI ───────────────────────────────────────────────────────────────────────

def main() -> None:
    p = argparse.ArgumentParser(
        description="Ajtai hash binding bounds for the DAS Merkle tree.")
    p.add_argument("--internal", action="store_true",
                   help="internal node hash (default: leaf hash)")
    p.add_argument("--k", type=int, default=4,
                   help="leaf digits per coefficient (default: 4)")
    p.add_argument("--g", type=int, default=128,
                   help="leaf columns, the widest in use (default: 128)")
    p.add_argument("--normsq-req", type=int, default=None,
                   help="check this leaf normsq_req instead of searching")
    p.add_argument("--wcom", action="store_true",
                   help="leaf commitment middle layer B_w, per n_leaves")
    p.add_argument("--n-leaves", type=int, nargs="+", default=WCOM_N_LEAVES,
                   help="n_leaves values for --wcom (default: the bench configs)")
    args = p.parse_args()
    if args.wcom:
        print(f"=== leaf commitment B_w ∈ R_q^{{{WCOM_RANK} × 12n}}, "
              f"beta = 2·sqrt(n·{DIGEST_NORMSQ_REQ}) ===")
        worst = None
        for n in args.n_leaves:
            print(f"n_leaves = {n}:")
            bits = report(WCOM_RANK, n * WCOM_DIG, 4 * n, DIGEST_NORMSQ_REQ)
            worst = bits if worst is None else min(worst, bits)
        print()
        print(f"Result: rank {WCOM_RANK} gives >= {worst:.2f} bits over "
              f"n_leaves {args.n_leaves} "
              f"({'✓' if worst >= SEC_TARGET else '✗'} {SEC_TARGET}-bit target)")
        return
    if args.internal and args.normsq_req is not None:
        p.error("--normsq-req applies to the leaf hash only")

    n_hat = N_HAT_0
    if args.internal:
        name, m_cols, factor = "internal node", INTERNAL_COLS, INTERNAL_BETA_SQ_FACTOR
        beta = "2·sqrt(2·normsq_req)"
    else:
        name, m_cols, factor = "leaf", args.k * args.g, LEAF_BETA_SQ_FACTOR
        beta = "2·sqrt(normsq_req)"
    print(f"=== {name} hash: A ∈ R_q^{{{n_hat} × {m_cols}}}, "
          f"SIS n={n_hat*N}, m={m_cols*N}, beta = {beta} ===")

    if args.normsq_req is not None:
        report(n_hat, m_cols, factor, args.normsq_req)
        return

    nsq = max_normsq(n_hat, m_cols, factor)
    print()
    print(f"Result: {name} normsq_req <= {nsq}  (2^{math.log2(nsq):.4f})")


if __name__ == "__main__":
    main()
