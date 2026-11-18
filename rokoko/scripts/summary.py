import glob
import os
import re
import statistics
import sys

SECS = {"ms": 1e-3, "s": 1.0}


def find(pattern, text):
    m = re.search(pattern, text, re.M)
    if not m:
        raise SystemExit(f"summary.py: no match for {pattern!r}")
    return m


def secs(m, i=1):
    return float(m[i]) * SECS[m[i + 1]]


def parse(log, timing):
    t = open(log, encoding="utf-8").read()
    totals = find(r"^ total\s+([\d.]+) (ms|s) │ total\s+([\d.]+) (ms|s)", t)
    bandwidth = find(r"^ (\d+ / \d+ Mbps) │.*?([\d.]+) MiB/s", t)
    rss = find(r"Maximum resident set size \(kbytes\): (\d+)", open(timing).read())
    return {
        "security": t.splitlines()[0].split(" · ")[2],
        "bandwidth": bandwidth[1],
        "prover": secs(totals),
        "prove": secs(find(r"^ prove\s+([\d.]+) (ms|s) │", t)),
        "commit": secs(find(r"^ commit\s+([\d.]+) (ms|s) │", t)),
        "verifier": secs(totals, 3),
        "proof": float(find(r"^\s+proof\s+([\d.]+) KB", t)[1]),
        "package": float(find(r"^ package\s+([\d.]+) KB", t)[1]),
        "upload": float(find(r"^ upload\s+= .*?([\d.]+) MiB", t)[1]),
        "download": float(find(r"^ download = .*?([\d.]+) KB", t)[1]),
        "throughput": float(bandwidth[2]),
        "rss": int(rss[1]) / 2**20,
    }


def fmt(s):
    return f"{s * 1e3:.1f} ms" if s < 0.99995 else f"{s:.2f} s"


def main(out):
    runs = {}
    for log in glob.glob(os.path.join(out, "rokoko-*-*.log")):
        m = re.fullmatch(r"rokoko-(.+)-(\d+)\.log", os.path.basename(log))
        if m:
            runs.setdefault(m[1], []).append(parse(log, log[:-4] + ".time"))
    if not runs:
        raise SystemExit(f"summary.py: no rokoko logs in {out}")

    order = sorted(runs, key=lambda k: (int(re.sub(r"\D", "", k) or 0), k))
    bandwidths = {r["bandwidth"] for reps in runs.values() for r in reps}
    security = {r["security"] for reps in runs.values() for r in reps}
    print(f"# ajtai-merkle (rokoko, {', '.join(sorted(security))})\n")
    print(f"Medians over reps. Throughput is full DAS at B_up / B_down = {', '.join(sorted(bandwidths))}.")
    print("KB = 1024 B, as in the report.\n")
    print("| preset | reps | prover total | prove | commit | verifier total | proof | package"
          " | upload | download | throughput | peak RSS |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|")
    for key in order:
        reps = runs[key]
        med = {k: statistics.median(r[k] for r in reps) for k in reps[0] if k not in ("security", "bandwidth")}
        print(f"| {key} | {len(reps)} | {fmt(med['prover'])} | {fmt(med['prove'])}"
              f" | {fmt(med['commit'])} | {fmt(med['verifier'])} | {med['proof']:.1f} KB"
              f" | {med['package']:.1f} KB | {med['upload']:.2f} MiB | {med['download']:.1f} KB"
              f" | {med['throughput']:.2f} MiB/s | {med['rss']:.1f} GiB |")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else ".")
