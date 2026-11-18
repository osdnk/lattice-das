RNS primes: [4398054899713, 4398205894657, 4398222671873],  product ~ 2^126.0
# bench_das provenance
# date: 2026-11-09 21:51:39 UTC
# cpu: AMD EPYC 9R05 64-Core Processor (48 online)
# cpufreq governor: performance, intel_pstate no_turbo: unknown
# compiler: Ubuntu Clang 21.1.8 (6ubuntu1)
# reps: 3, warmup: yes, configs run: 3
# threads: 1 (pinned to cpu0)
# B_up (Mbps): 200, B_down (Mbps): 50
# data seed base: 12345+ci, sampling seed base: 0x5A5A5A5A+ci
# build CFLAGS: -std=gnu2x -Wall -Wextra -Wmissing-prototypes -Wredundant-decls -Wshadow -Wpointer-arith -Wno-unused-function -Wfatal-errors -flto -fwrapv -ffast-math -march=native -mtune=native -O3 -DNDEBUG
# labrados: af26b0f
# demo source sha256: b63e63317f701cfcd2190f031e0ada7ed08baef6ddbf0087d748955f65168565
#

## 38 MB, n_leaves = 128 (g = 512, n_paths = 10) - OK, 3 reps, peak RSS 6.83 GiB

| timing (median over OK reps) | |
|---|---|
| **T_builder_compute** | **6.59 s** |
| ├ T_witness | 732.04 ms |
| │ ├ T_encode | 386.26 ms |
| │ ├ T_decompose | 71.69 ms |
| │ ├ T_merkle | 137.92 ms |
| │ └ T_wcom | 136.17 ms |
| ├ T_statement | 395.61 ms |
| │ ├ T_hashcnst | 3.83 ms |
| │ ├ T_wcomcnst | 1.85 ms |
| │ ├ T_parity | 389.46 ms |
| │ └ T_params | 0.48 ms |
| ├ T_prove | 5.47 s |
| └ T_compute-path | 0.12 ms |
| **T_verifier_compute** | **2.61 s** |
| ├ T_vstmt | 398.67 ms |
| ├ T_verify-paths | 19.22 ms |
| │ ├ T_samp-decomp | 3.66 ms |
| │ └ T_path-check | 15.57 ms |
| └ T_verify-proof | 2.20 s |
| T_download (50 Mbps) | 1.06 s |

Each row is its own median, so children need not sum exactly to their parent.

| size (wire) | |
|---|---|
| D_payload | 38.00 MiB |
| D_codeword | 76.00 MiB |
| D_commit | 9728 B |
| D_proof | 107.93 KiB |
| D_paths | 3.28 MiB |
| D_sampled | 6342.50 KiB |
| upload total | 79.40 MiB |
| download total | 6459.93 KiB |

| B_up (Mbps) | T_upload | T_builder | T_verifier | T_total | throughput |
|---|---|---|---|---|---|
| 200 | 3.33 s | 9.92 s | 3.67 s | 13.51 s | 2.81 MiB/s |

## 76 MB, n_leaves = 512 (g = 256, n_paths = 14) - OK, 3 reps, peak RSS 13.52 GiB

| timing (median over OK reps) | |
|---|---|
| **T_builder_compute** | **15.22 s** |
| ├ T_witness | 1.39 s |
| │ ├ T_encode | 680.55 ms |
| │ ├ T_decompose | 154.33 ms |
| │ ├ T_merkle | 276.85 ms |
| │ └ T_wcom | 277.17 ms |
| ├ T_statement | 794.21 ms |
| │ ├ T_hashcnst | 16.53 ms |
| │ ├ T_wcomcnst | 8.48 ms |
| │ ├ T_parity | 768.51 ms |
| │ └ T_params | 0.69 ms |
| ├ T_prove | 13.03 s |
| └ T_compute-path | 0.82 ms |
| **T_verifier_compute** | **4.94 s** |
| ├ T_vstmt | 799.19 ms |
| ├ T_verify-paths | 13.82 ms |
| │ ├ T_samp-decomp | 2.54 ms |
| │ └ T_path-check | 11.28 ms |
| └ T_verify-proof | 4.13 s |
| T_download (50 Mbps) | 793.54 ms |

Each row is its own median, so children need not sum exactly to their parent.

| size (wire) | |
|---|---|
| D_payload | 76.00 MiB |
| D_codeword | 152.00 MiB |
| D_commit | 9728 B |
| D_proof | 105.36 KiB |
| D_paths | 16.88 MiB |
| D_sampled | 4728.50 KiB |
| upload total | 168.99 MiB |
| download total | 4843.36 KiB |

| B_up (Mbps) | T_upload | T_builder | T_verifier | T_total | throughput |
|---|---|---|---|---|---|
| 200 | 7.09 s | 22.31 s | 5.74 s | 27.93 s | 2.72 MiB/s |

## 152 MB, n_leaves = 1024 (g = 256, n_paths = 19) - OK, 3 reps, peak RSS 26.79 GiB

| timing (median over OK reps) | |
|---|---|
| **T_builder_compute** | **39.04 s** |
| ├ T_witness | 2.80 s |
| │ ├ T_encode | 1.35 s |
| │ ├ T_decompose | 341.89 ms |
| │ ├ T_merkle | 556.09 ms |
| │ └ T_wcom | 555.25 ms |
| ├ T_statement | 1.59 s |
| │ ├ T_hashcnst | 33.59 ms |
| │ ├ T_wcomcnst | 16.98 ms |
| │ ├ T_parity | 1.54 s |
| │ └ T_params | 1.04 ms |
| ├ T_prove | 34.63 s |
| └ T_compute-path | 1.96 ms |
| **T_verifier_compute** | **9.63 s** |
| ├ T_vstmt | 1.59 s |
| ├ T_verify-paths | 19.19 ms |
| │ ├ T_samp-decomp | 3.46 ms |
| │ └ T_path-check | 15.73 ms |
| └ T_verify-proof | 8.01 s |
| T_download (50 Mbps) | 1.08 s |

Each row is its own median, so children need not sum exactly to their parent.

| size (wire) | |
|---|---|
| D_payload | 152.00 MiB |
| D_codeword | 304.00 MiB |
| D_commit | 9728 B |
| D_proof | 107.41 KiB |
| D_paths | 37.50 MiB |
| D_sampled | 6488.50 KiB |
| upload total | 341.61 MiB |
| download total | 6605.41 KiB |

| B_up (Mbps) | T_upload | T_builder | T_verifier | T_total | throughput |
|---|---|---|---|---|---|
| 200 | 14.33 s | 53.36 s | 10.71 s | 64.07 s | 2.37 MiB/s |

## Summary (compute times, then Full DAS throughput in MiB/s per B_up; median over OK repetitions; B_down = 50 Mbps)

| data | n_leaves | T_builder_compute | T_verifier_compute | 200 Mbps | status |
|---|---|---|---|---|---|
| 38 MB | 128 | 6.59 s | 2.61 s | 2.81 | OK |
| 76 MB | 512 | 15.22 s | 4.94 s | 2.72 | OK |
| 152 MB | 1024 | 39.04 s | 9.63 s | 2.37 | OK |
