# Results

`20261109T214935Z-ip-172-31-26-26` holds the output of one full run of `run_all.sh` with the code in this repository, on an AWS machine with an AMD EPYC 9R05 CPU and 188 GiB of RAM. Its files are

- `machine.txt`, the CPU, memory, frequency settings and compiler versions,
- `rokoko-summary.md`, with `rokoko-<preset>-<rep>.log` and `.time` for every run (see [`../rokoko/README.md`](../rokoko/README.md)),
- `labrador.md` and `labrador.csv` (see [`../labrador/README.md`](../labrador/README.md)),
- `leanda-summary.md`, with `leanda-<profile>-<rep>.log` and `.time` for every run and the path measurements `leanda-paths.json` (see [`../leanda/README.md`](../leanda/README.md)).
