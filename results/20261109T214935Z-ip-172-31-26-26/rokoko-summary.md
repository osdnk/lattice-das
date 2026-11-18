# ajtai-merkle (rokoko, 128-bit)

Medians over reps. Throughput is full DAS at B_up / B_down = 200 / 50 Mbps.
KB = 1024 B, as in the report.

| preset | reps | prover total | prove | commit | verifier total | proof | package | upload | download | throughput | peak RSS |
|---|---|---|---|---|---|---|---|---|---|---|---|
| data_50 | 3 | 5.23 s | 4.42 s | 204.3 ms | 13.3 ms | 145.1 KB | 2117.2 KB | 103.98 MiB | 2117.2 KB | 5.02 MiB/s | 12.7 GiB |
| data_100 | 3 | 6.60 s | 5.20 s | 359.3 ms | 19.6 ms | 145.1 KB | 4017.1 KB | 203.98 MiB | 4017.1 KB | 6.32 MiB/s | 14.0 GiB |
| data_200 | 3 | 11.55 s | 8.77 s | 715.1 ms | 26.7 ms | 145.3 KB | 6061.8 KB | 408.29 MiB | 6061.8 KB | 6.74 MiB/s | 23.2 GiB |
