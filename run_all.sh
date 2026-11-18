#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

usage() {
    cat <<EOF
usage: $0 [--install] [--reps N] [--quick] [--out DIR]
  --install    install dependencies (apt, rustup nightly) first
  --reps N     repetitions per config (default 3)
  --quick      smallest config of each, 1 rep
  --out DIR    output directory (default results/<UTC timestamp>-<hostname>)
EOF
}

install=0 out="" pass=()
while (($#)); do
    case $1 in
        --install) install=1; shift ;;
        --reps) pass+=(--reps "$2"); shift 2 ;;
        --quick) pass+=(--quick); shift ;;
        --out) out=$2; shift 2 ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
done

warn() { echo "WARNING: $*" >&2; }
die() { echo "ERROR: $*" >&2; exit 1; }

install_deps() {
    local sudo=""
    ((EUID == 0)) || sudo=sudo
    $sudo apt-get update
    $sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y \
        build-essential clang lld git python3 time curl pkg-config
    if [[ ! -x $HOME/.cargo/bin/rustup ]]; then
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
            | sh -s -- -y --profile minimal --default-toolchain nightly
    fi
    "$HOME/.cargo/bin/rustup" toolchain install nightly --profile minimal
}

machine_info() {
    local clang
    clang=$(command -v clang || echo "$HOME/miniforge3/envs/clang/bin/clang")
    echo "# date";      date -u
    echo; echo "# uname";  uname -a
    echo; echo "# lscpu";  lscpu
    echo; echo "# free -g"; free -g
    echo; echo "# governor"
    cat /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor 2> /dev/null | sort | uniq -c || echo "n/a"
    echo; echo "# turbo"
    if [[ -r /sys/devices/system/cpu/intel_pstate/no_turbo ]]; then
        echo "intel_pstate no_turbo: $(cat /sys/devices/system/cpu/intel_pstate/no_turbo)"
    elif [[ -r /sys/devices/system/cpu/cpufreq/boost ]]; then
        echo "cpufreq boost: $(cat /sys/devices/system/cpu/cpufreq/boost)"
    else
        echo "n/a"
    fi
    echo; echo "# versions"
    (cd "$root/rokoko" && rustc --version && cargo --version)
    if [[ -x $clang ]]; then "$clang" --version | head -1; else echo "clang: not found"; fi
}

if ((install)); then install_deps; fi
export PATH="$HOME/.cargo/bin:$PATH"

out=${out:-$root/results/$(date -u +%Y%m%dT%H%M%SZ)-$(hostname -s)}
mkdir -p "$out"
out=$(cd "$out" && pwd)
echo "results: $out"

machine_info > "$out/machine.txt" 2>&1
grep -qw avx512ifma /proc/cpuinfo || warn "CPU lacks avx512ifma; rokoko falls back to slower paths"
(($(awk '/MemTotal/ { print $2 }' /proc/meminfo) >= 30 * 1024 * 1024)) \
    || warn "RAM under 32 GB; the largest rokoko and LaBRADOR configs peak around 27 GB"
(($(awk '/MemTotal/ { print $2 }' /proc/meminfo) >= 96 * 1024 * 1024)) \
    || warn "RAM under 96 GB; LeanDA blob-ext-4x-c32-32 may be killed (it is skipped in the summary)"

"$root/rokoko/run.sh" "${pass[@]}" --out "$out"
"$root/labrador/run.sh" "${pass[@]}" --out "$out"
"$root/leanda/run.sh" "${pass[@]}" --out "$out"

echo
cat "$out/rokoko-summary.md"
echo
echo "# LaBRADOR"
sed -n '/^## Summary/,$p' "$out/labrador.md"
echo
cat "$out/leanda-summary.md"
echo
echo "results: $out"
