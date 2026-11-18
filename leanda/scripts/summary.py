"""LeanDA full-DAS throughput at B_up 200 / B_down 50 from leanda/run.sh output, all paths counted."""
import glob, json, os, re, statistics as st, sys

out = sys.argv[1]
MIB = 2**20
PROFILES = {"blob-ext-14": (14, 8192, 16384, 16), "blob-ext-2x-14": (14, 16384, 32768, 32),
            "blob-ext-4x-c32-14": (14, 32768, 65536, 32), "blob-ext-4x-14": (14, 32768, 65536, 64),
            "blob-ext-2x-32": (32, 16384, 32768, 32), "blob-ext-4x-c32-32": (32, 32768, 65536, 32)}
paths = {(p["format"], p["columns"]): p for p in json.load(open(f"{out}/leanda-paths.json"))["measurements"]}

def rep(log):
    row = next(l for l in open(log) if l.startswith("| blob"))
    r = [c.strip() for c in row.strip().strip("|").split("|")]
    t = open(log[:-4] + ".time").read()
    kib = lambda x: float(x.split()[0]) * 1024
    secs = lambda x: float(x.rstrip("s"))
    d = dict(Q=int(r[4]), commit=kib(r[6]), proof=kib(r[7]), sample=kib(r[8]))
    d.update(zip(["enc", "pre", "prove", "open", "rebuild", "verify", "vopen"], map(secs, r[9:16])))
    d["rss"] = int(re.search(r"Maximum resident set size \(kbytes\): (\d+)", t)[1]) / 2**20
    d["cpu"] = int(re.search(r"Percent of CPU this job got: (\d+)%", t)[1])
    return d

print("# LeanDA (multi-threaded as shipped), B_up 200 / B_down 50\n")
print("| profile | reps | payload MiB | prove s | prover s | verifier ms | proof KiB | upload MiB | download KiB | T_total s | throughput MiB/s | CPU | peak RSS GiB |")
print("|---|---|---|---|---|---|---|---|---|---|---|---|---|")
for name, (n, k, m, c) in PROFILES.items():
    logs = [l for l in sorted(glob.glob(f"{out}/leanda-{name}-*.log")) if any(x.startswith("| blob") for x in open(l))]
    if not logs:
        continue
    reps = [rep(l) for l in logs]
    s = {key: st.median(r[key] for r in reps) for key in reps[0]}
    ap = paths[("final-root", m // c)]
    payload, codeword = n * k * 5 * 31 / 8, n * m * 5 * 4
    up = codeword + s["commit"] + s["proof"] + ap["all_path_bytes"]
    down = s["commit"] + s["proof"] + s["sample"]
    pc = s["enc"] + s["pre"] + s["prove"] + s["open"] + ap["mean_seconds"]
    vc = s["rebuild"] + s["verify"] + s["vopen"]
    T = pc + vc + up * 8 / 200e6 + down * 8 / 50e6
    print(f"| {name} | {len(reps)} | {payload/MIB:.2f} | {s['prove']:.2f} | {pc:.2f} | {vc*1e3:.0f} | {s['proof']/1024:.1f} | {up/MIB:.2f} | {down/1024:.1f} | {T:.2f} | {payload/MIB/T:.3f} | {s['cpu']:.0f}% | {s['rss']:.1f} |")
