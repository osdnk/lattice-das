# das

Lattice-based Data Availability Sampling. The data matrix is Reed–Solomon
encoded, committed to with a binary Ajtai–Merkle tree, and a single
LaBRADOR proof shows that the committed matrix is a codeword and that the
tree is well formed. Clients sample leaves and check their Merkle openings.
The whole pipeline is in C and is benchmarked end to end at 38–152 MB.

The codeword is a g·N × n_leaves table over F_q (N = 256 is the ring
degree) whose rows are rate-1/2 Reed–Solomon codewords. Each column, g ring
elements, is one leaf. Code membership is a single linear constraint,
batched with two binary ring challenges. The challenges are derived only
after the builder has published a layered Ajtai commitment u to every
leaf, whose opening the same proof shows, so the batching relies on u
being binding rather than on the Merkle root. The tree uses its own
commitment key, separate from LaBRADOR's.

## Dependencies

- `labrador-das`, included in this artifact next to this directory as
  `../labrador-das`. It is a fork of
  [lazer-crypto/labrador](https://github.com/lazer-crypto/labrador) with the
  DAS code added in `das.c`/`das.h` (its README lists every change against
  upstream), and this repo compiles those sources directly. To use a copy
  elsewhere, pass `make LABRADOS=/path/to/labrador-das`.
- A CPU with AVX-512, which the LaBRADOR code requires both to compile and
  to run.
- Memory: the benchmark peaks at about 7 GiB at 38 MB, 14 GiB at 76 MB
  and 27 GiB at 152 MB. Use `--config` to run only the sizes that fit.
- clang, git, and Rust via rustup. `rs-encode/rust-toolchain.toml` pins
  `nightly-2026-08-17`. On the first build, rustup installs that toolchain
  and Cargo fetches the pinned
  [rokoko](https://github.com/lattice-arguments/rokoko) dependency.
- Optional, for `scripts/merkle_params_sizing.py`: Sage, and
  [lattice-estimator](https://github.com/malb/lattice-estimator) checked out
  as `../lattice-estimator`.

```
workspace/
├── labrador-das/        # LaBRADOR with the DAS code
├── lattice-estimator/   # optional
└── das/                 # this repo
```

## Build and run

```sh
make                 # builds rs-encode, bench_das and check_das
make check           # tamper tests: every broken input must be rejected
./bench_das          # full benchmark: 3 sizes × 3 shapes, 3 reps each
./bench_das --config "38 MB" --reps 5 --raw out.csv   # see ./bench_das --help
```

`bench_das` runs every stage: encode, decompose leaves, build the tree, commit
to the leaves, compute every leaf's opening, client sampling, the hash,
leaf-commitment and parity constraints, prove, and verify. The verifier rebuilds its statement from public data
only, and each client checks the columns it downloaded itself. Each
repetition runs in its own forked child, pinned to one CPU. Prover and
verifier both run cold: the prover's freed heap is returned to the kernel
before the verifier starts, so neither reuses the other's faulted pages.
The report gives median timings, wire sizes, and an end-to-end throughput: payload
divided by the time from the start of encoding until the first verifier
accepts, at the given upload and download bandwidths. The full model is in
the header of [demo/bench_das.c](demo/bench_das.c).

## Parameters

- **Shapes and samples per client**: `python3 scripts/sampling.py --data_mb <size>`
  lists, for each data size, every power-of-two leaf count up to 4096
  (`--max_leaves`) with its leaf width g, the client download, and the
  number of samples Q each client needs for 2^-40 soundness with 10,000
  nodes and eps = 0.01 (bound from
  [Revisiting Secure DAS in One and Two Dimensions](https://ethresear.ch/t/22762)).
- **Norm bounds**: `python3 scripts/merkle_params_sizing.py [--internal]`
  gives the largest certified norm per witness that keeps the leaf hash and
  the internal-node hash 128-bit binding (ℓ₂-SIS, lattice-estimator). The
  bounds are 2^48.12 for a leaf and 2^47.12 for a digest witness.
  `demo/das_setup.h` uses values within both. With `--wcom`, it checks the
  leaf commitment's rank-5 middle layer at those bounds: at least 165 bits
  for every benchmarked n_leaves up to 1024.

## Layout

| path | contents |
|---|---|
| `demo/bench_das.c` | the benchmark |
| `demo/check_das.c` | tamper tests |
| `demo/das_setup.h` | setup shared by both |
| `scripts/` | sampling and norm-bound sizing |
| `rs-encode/` | RS encoder (Rust, C ABI) |

