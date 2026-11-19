# Lattice-based data availability sampling

This repository is the artifact of the paper. It contains two implementations of data availability sampling (DAS) from lattices, the LeanDA implementation they are compared with, and the benchmark results.

| folder | contents |
|---|---|
| [`rokoko/`](rokoko/) | DAS from an Ajtai–Merkle tree whose well-formedness is proved with the RoKoko SNARK (Rust) |
| [`labrador/`](labrador/) | DAS from an Ajtai–Merkle tree whose well-formedness is proved with LaBRADOR (C) |
| [`leanda/`](leanda/) | a benchmark runner for the LeanDA implementation |
| [`results/`](results/) | outputs of the benchmark runs |

Each folder has its own README with build and run instructions.

## Requirements

- Linux on x86-64 with AVX-512. LaBRADOR needs AVX-512 to compile and run, and the RoKoko implementation uses AVX-512 IFMA when the CPU has it.
- clang and lld, Rust through rustup with a nightly toolchain, Python 3, git, and GNU time (`/usr/bin/time`).
- Network access on the first build, for the Cargo dependencies and the LeanDA sources.
- Memory. The largest configurations peak at about 23 GiB (RoKoko), 27 GiB (LaBRADOR) and 64 GiB (LeanDA profile `blob-ext-4x-c32-32`).

## Running all benchmarks

```sh
./run_all.sh --install   # Ubuntu: installs the packages above and rustup, then runs everything
./run_all.sh             # runs everything
./run_all.sh --quick     # smallest configuration of each system, one repetition
```

`--reps N` sets the repetitions per configuration (default 3) and `--out DIR` the output folder (default `results/<UTC time>-<host>`). The script writes the machine description to `machine.txt`, runs `rokoko/run.sh`, `labrador/run.sh` and `leanda/run.sh` in turn, and prints their summaries.

All three systems report the end-to-end DAS throughput at 200 Mbps upload and 50 Mbps download bandwidth. The RoKoko and LaBRADOR implementations run on one core. LeanDA runs multi-threaded.
