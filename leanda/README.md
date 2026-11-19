# LeanDA

A benchmark runner for the LeanDA implementation, [PQ-DAS](https://github.com/LongMeng-Crypto/PQ-DAS). On its first run, `run.sh` clones PQ-DAS at commit `6491082` of branch `V2/V3-Demo` into `PQ-DAS/` and uses it unmodified. It runs multi-threaded, with as many threads as the machine offers.

## Build and run

```sh
./run.sh                                        # all profiles below, 3 repetitions each
./run.sh --quick                                # blob-ext-4x-14 once
./run.sh --profiles "blob-ext-14 blob-ext-2x-14" --reps 1 --out DIR
```

`run.sh` builds `pq_das` and runs each profile with `--version v3_ext --skip-reconstruction`. The profiles are `blob-ext-14`, `blob-ext-2x-14`, `blob-ext-4x-c32-14` and `blob-ext-4x-14` with 14 rows, and `blob-ext-2x-32` and `blob-ext-4x-c32-32` with 32 rows. A profile that fails, for example from lack of memory, is recorded in `leanda-failures.txt` and the others still run. `blob-ext-2x-32` peaks at about 33 GiB and `blob-ext-4x-c32-32` at about 64 GiB.

The script first runs `pq_das --all-opening-paths-only`, which measures the Merkle paths of all columns (`leanda-paths.json`). `scripts/summary.py` then writes `leanda-summary.md` with the medians and the end-to-end throughput at 200 Mbps upload and 50 Mbps download, with the paths of all columns counted in the upload.
