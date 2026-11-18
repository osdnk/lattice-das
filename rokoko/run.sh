#!/usr/bin/env bash
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(dirname "$here")

usage() {
    cat <<EOF
usage: $0 [--reps N] [--quick] [--out DIR]
  --reps N     repetitions per preset (default 3)
  --quick      data_50 only, 1 rep
  --out DIR    output directory (default results/<UTC timestamp>-<hostname>)
EOF
}

reps=3 quick=0 out=""
presets="data_50 data_100 data_200"
while (($#)); do
    case $1 in
        --reps) reps=$2; shift 2 ;;
        --quick) quick=1; shift ;;
        --out) out=$2; shift 2 ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
done
if ((quick)); then reps=1 presets=data_50; fi
out=${out:-$root/results/$(date -u +%Y%m%dT%H%M%SZ)-$(hostname -s)}
mkdir -p "$out"
out=$(cd "$out" && pwd)

export PATH="$HOME/.cargo/bin:$PATH"
[[ -x /usr/bin/time ]] || { echo "/usr/bin/time not found (apt install time)" >&2; exit 1; }
cd "$here"

echo "[rokoko] building"
cargo build --release
bin=$here/target/release/ajtai-merkle

for preset in $presets; do
    for rep in $(seq "$reps"); do
        name=$out/rokoko-$preset-$rep
        echo "[rokoko] $preset rep $rep/$reps"
        /usr/bin/time -v "$bin" "$preset" > "$name.log" 2> "$name.time" \
            || { echo "[rokoko] failed, see $name.log and $name.time" >&2; exit 1; }
    done
done

python3 "$here/scripts/summary.py" "$out" > "$out/rokoko-summary.md"
echo "[rokoko] wrote $out/rokoko-summary.md"
