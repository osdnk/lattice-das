# DAS with LaBRADOR

A C implementation of data availability sampling in which one LaBRADOR proof shows that an Ajtai–Merkle tree commits to a Reed–Solomon codeword.

| folder | contents |
|---|---|
| [`das/`](das/) | the DAS pipeline and its benchmark, see [`das/README.md`](das/README.md) for the construction, parameters and options |
| [`labrador-das/`](labrador-das/) | LaBRADOR with the DAS constraints, compiled into `das/` |

## Build and run

Requirements are listed in [`das/README.md`](das/README.md). `run.sh` picks clang, adds lld when the default linker cannot link with `-flto`, builds `das/`, and runs the shape with the highest throughput for each data size.

```sh
./run.sh                 # 38 MB/128 leaves, 76 MB/512 leaves and 152 MB/1024 leaves, 3 repetitions each
./run.sh --quick         # 38 MB/128 leaves once
./run.sh --reps 5 --out DIR
```

It writes the benchmark report to `labrador.md` and the raw measurements to `labrador.csv`, with the throughput computed at 200 Mbps upload and 50 Mbps download. The benchmark peaks at about 7 GiB at 38 MB, 14 GiB at 76 MB and 27 GiB at 152 MB.

To run every shape, or to build and test by hand, use `make`, `make check` and `./bench_das --help` in `das/`.
