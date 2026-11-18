#!/usr/bin/env bash
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(dirname "$here")

usage() {
    cat <<EOF
usage: $0 [--reps N] [--quick] [--out DIR]
  --reps N     repetitions per config (default 3)
  --quick      only 38 MB/128, 1 rep
  --out DIR    output directory (default results/<UTC timestamp>-<hostname>)
EOF
}

reps=3 quick=0 out=""
configs=("38 MB/128" "76 MB/512" "152 MB/1024")
while (($#)); do
    case $1 in
        --reps) reps=$2; shift 2 ;;
        --quick) quick=1; shift ;;
        --out) out=$2; shift 2 ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
done
if ((quick)); then reps=1 configs=("38 MB/128"); fi
out=${out:-$root/results/$(date -u +%Y%m%dT%H%M%SZ)-$(hostname -s)}
mkdir -p "$out"
out=$(cd "$out" && pwd)

export PATH="$HOME/.cargo/bin:$PATH"
[[ -f $here/das/Makefile && -f $here/labrador-das/das.c ]] \
    || { echo "das/ or labrador-das/ missing next to run.sh" >&2; exit 1; }

cc=$(command -v clang || true)
if [[ -z $cc && -x $HOME/miniforge3/envs/clang/bin/clang ]]; then cc=$HOME/miniforge3/envs/clang/bin/clang; fi
[[ -n $cc ]] || { echo "clang not found (apt install clang lld)" >&2; exit 1; }

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
echo 'int main(void) { return 0; }' > "$tmp/t.c"
if "$cc" -flto "$tmp/t.c" -o "$tmp/t" 2> /dev/null; then
    :
elif "$cc" -flto -fuse-ld=lld "$tmp/t.c" -o "$tmp/t" 2> /dev/null; then
    cc="$cc -fuse-ld=lld"
else
    echo "$cc cannot link with -flto: needs gold with LLVMgold.so, or lld (apt install lld)" >&2
    exit 1
fi

echo "[labrador] building with CC=$cc"
make -C "$here/das" CC="$cc" LABRADOS=../labrador-das

args=()
for c in "${configs[@]}"; do args+=(--config "$c"); done
echo "[labrador] running ${configs[*]}, $reps rep(s)"
"$here/das/bench_das" "${args[@]}" --reps "$reps" --bup 200 --bdown 50 --raw "$out/labrador.csv" > "$out/labrador.md"
echo "[labrador] wrote $out/labrador.md"
