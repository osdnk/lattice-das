#!/usr/bin/env bash
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(dirname "$here")

usage() {
    cat <<EOF2
usage: $0 [--reps N] [--quick] [--profiles "P ..."] [--out DIR]
  --reps N     repetitions per profile (default 3)
  --quick      only blob-ext-4x-14, 1 rep
  --profiles   space-separated pq_das profiles (default: 1x/2x/4x at 14 rows, 2x and 4x-c32 at 32 rows)
  --out DIR    output directory (default results/<UTC timestamp>-<hostname>)
LeanDA runs multi-threaded as shipped (thread count = available parallelism).
blob-ext-4x-c32-32 needs more than 56 GB of RAM (blob-ext-2x-32 about 35 GB).
EOF2
}

reps=3 quick=0 out=""
profiles=(blob-ext-14 blob-ext-2x-14 blob-ext-4x-c32-14 blob-ext-4x-14 blob-ext-2x-32 blob-ext-4x-c32-32)
while (($#)); do
    case $1 in
        --reps) reps=$2; shift 2 ;;
        --quick) quick=1; shift ;;
        --profiles) read -ra profiles <<< "$2"; shift 2 ;;
        --out) out=$2; shift 2 ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
done
if ((quick)); then reps=1 profiles=(blob-ext-4x-14); fi
out=${out:-$root/results/$(date -u +%Y%m%dT%H%M%SZ)-$(hostname -s)}
mkdir -p "$out"
out=$(cd "$out" && pwd)

export PATH="$HOME/.cargo/bin:$PATH"
repo=https://github.com/LongMeng-Crypto/PQ-DAS.git rev=64910825ab3f8cf3034f39f3fe10c08f9ad49e44
if [[ ! -f $here/PQ-DAS/Cargo.toml ]]; then
    git clone --branch V2/V3-Demo --single-branch "$repo" "$here/PQ-DAS"
    git -C "$here/PQ-DAS" checkout -q --detach "$rev"
fi

(cd "$here/PQ-DAS" && cargo build --release -p pq_das)
bin=$here/PQ-DAS/target/release/pq_das

"$bin" --all-opening-paths-only --path-benchmark-output "$out/leanda-paths.json" > "$out/leanda-paths.log"
for ((rep = 1; rep <= reps; rep++)); do
    for p in "${profiles[@]}"; do
        echo "leanda $p rep $rep"
        /usr/bin/time -v "$bin" --version v3_ext --profile "$p" --skip-reconstruction \
            > "$out/leanda-$p-$rep.log" 2> "$out/leanda-$p-$rep.time" \
            || echo "leanda $p rep $rep failed (exit $?)" | tee -a "$out/leanda-failures.txt" >&2
    done
done
python3 "$here/scripts/summary.py" "$out" > "$out/leanda-summary.md"
cat "$out/leanda-summary.md"
