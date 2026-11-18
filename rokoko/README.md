# DAS with RoKoko

A Rust implementation of data availability sampling in which one RoKoko proof shows that an Ajtai–Merkle tree commits to a Reed–Solomon codeword. It builds on the [rokoko](https://github.com/lattice-arguments/rokoko) library, which Cargo fetches at the revision pinned in `Cargo.toml`.

## Construction

The data is a matrix over F_q with q = 2^50 − 447. Each row is Reed–Solomon encoded at rate 1/2. Each column of the codeword is split into 7-bit digits, packed into ring elements of degree 128, and becomes one leaf of an Ajtai–Merkle tree. Layer 1 of the tree applies an Ajtai matrix to every leaf, and each higher layer applies one to the children of every node. Every layer below the root stores the binary decomposition of these hashes.

The prover commits to all layers of the tree in one RoKoko witness and proves, in one batched set of claims, that

- every node is the hash of its children and the top layer hashes to the public root,
- every leaf has ℓ2 norm at most a public bound,
- every row of the codeword lies in the Reed–Solomon code,
- the decomposed layers are binary.

The builder publishes the codeword with one Merkle path per column, the root and the proof. A client downloads the root, the proof and a fixed number of random columns with their paths. It verifies the proof and checks every path against the root.

## Presets

| preset | data | data matrix | codeword | leaf | columns per client | peak RSS |
|---|---|---|---|---|---|---|
| `data_50` | 50 MiB | 16384 × 512 | 16384 × 1024 | 1024 ring elements | 19 | 12.7 GiB |
| `data_100` | 100 MiB | 32768 × 512 | 32768 × 1024 | 2048 ring elements | 19 | 14.0 GiB |
| `data_200` | 200 MiB | 32768 × 1024 | 32768 × 2048 | 2048 ring elements | 29 | 23.2 GiB |

All presets target 128-bit security. The number of columns per client keeps below 2^-40 the probability that 1% of 10,000 clients accept data that cannot be reconstructed. The parameters are in `src/config.rs`.

## Build and run

The build uses the nightly toolchain (`rust-toolchain.toml`). `.cargo/config.toml` compiles for the native CPU and selects the 128-bit ring of the rokoko library, so build from this folder.

```sh
./run.sh                               # data_50, data_100 and data_200, 3 repetitions each
./run.sh --quick                       # data_50 once
./run.sh --reps 5 --out DIR
cargo run --release -- data_50         # one run, prints the report
```

`run.sh` writes `rokoko-<preset>-<rep>.log` (the report) and `rokoko-<preset>-<rep>.time` (`/usr/bin/time -v`) for every run, and `rokoko-summary.md` with the medians.

The report lists the prover and verifier stages with their times, the sizes of every published object, and the end-to-end throughput. The throughput is the data size divided by

T = prover time + verifier time + upload / B_up + download / B_down,

where the upload is the codeword, the root, the proof and all Merkle paths, the download is the root, the proof and the sampled columns with their paths, B_up = 200 Mbps and B_down = 50 Mbps. The one-time setup is reported separately and is excluded from T.

The prover and the verifier can also run on different machines.

```sh
./target/release/ajtai-merkle prove data_100 package.bin   # writes root, proof and the sampled openings
./target/release/ajtai-merkle verify package.bin
```

## Tests

```sh
cargo test --release
cargo test --release -- --include-ignored --test-threads=1   # adds the full-size data_50 tests, about 13 GiB each
```

## Hardness of the tree hashes

`linf_hardness.ipynb` computes the security of the ℓ∞-SIS instances of the tree hashes with the [lattice estimator](https://github.com/malb/lattice-estimator) and searches for the smallest prime modulus of each matrix that reaches the target. It runs in SageMath with the estimator cloned next to it as `lattice-estimator/`.
