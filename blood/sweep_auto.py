#!/usr/bin/env python3
"""`sweep_auto.py <count> <seed>`: random settings and negatives through the
automatic balance of Rust and Blood; every returned number must have the same
bits. Run from the worktree root."""
import importlib.util, os, random, shutil, subprocess, sys

spec = importlib.util.spec_from_file_location("sweep", "blood/sweep_lab.py")
sweep = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sweep)

count, seed = int(sys.argv[1]), int(sys.argv[2])
r = random.Random(seed)
u = lambda a, b: round(r.uniform(a, b), 3)
base = sweep.options(count, seed + 70001)
cases = []
for line in base:
    parts = [p for p in line.split() if not p.startswith(("w=", "h=", "balance="))]
    w, h = r.choice([(r.randint(1, 8), r.randint(1, 8)), (r.randint(20, 400), r.randint(20, 300)),
                     (r.randint(60, 200), r.randint(60, 200)), (r.randint(1025, 1300), r.randint(30, 200))])
    parts += [f"w={w}", f"h={h}", "autobal=1",
              f"neg={u(0.45, 0.8)},{u(0.45, 0.8)},{u(0.45, 0.8)},{u(0.5, 3.0)},{u(0.0, 0.2)}"]
    if r.random() < 0.5:
        a, b = sorted([u(0, 1), u(0, 1)]); c, d = sorted([u(0, 1), u(0, 1)])
        if a < b and c < d:
            parts.append(f"bounds={a},{c},{b},{d}")
    parts.append(f"point={u(-0.1, 1.1)},{u(-0.1, 1.1)}")
    if r.random() < 0.4:
        parts.append("cv_cast=" + str(r.choice([0, 0.5, 1])))
        ch = lambda: f"{u(0.2, 2)},{u(-0.3, 0.3)},{u(-0.2, 0.2)},{u(-1, 0)},{u(0, 1)}"
        parts.append(f"cv_fit={u(0, 1)},{ch()},{ch()}")
    if r.random() < 0.05:
        parts.append("spike=1")
    cases.append(" ".join(parts))

tmp = f"/tmp/labsweep-auto-{os.getpid()}"
frames = identical = 0
rejected = []
for at in range(0, len(cases), 50):
    shutil.rmtree(tmp, ignore_errors=True)
    os.makedirs(tmp)
    lines = {f"c{at + i}": c for i, c in enumerate(cases[at:at + 50])}
    listing = tmp + ".txt"
    for n, c in lines.items():
        open(listing, "w").write(f"{n} {c}\n")
        rs = subprocess.run([sweep.RUST, listing, "data", tmp], capture_output=True, text=True)
        if rs.returncode:
            sys.exit(f"rust failed: {rs.stderr[-2000:]}")
        rejected += [x for x in rs.stdout.splitlines() if x.startswith("RUSTERR")]
    open(listing, "w").write("".join(f"{n} {c}\n" for n, c in lines.items()))
    bl = subprocess.run([sweep.BLOOD, "check-auto", "data", listing, tmp], capture_output=True, text=True)
    if bl.returncode:
        sys.exit(f"blood failed ({bl.returncode}):\n{bl.stdout[-1500:]}\n{bl.stderr[-1500:]}")
    for x in bl.stdout.splitlines():
        if x.startswith("AUTO "):
            a = x.replace(",", "").split()
            frames += int(a[1]); identical += int(a[3])
        elif x.startswith("DIFFERS"):
            print(x, lines[x.split()[1]])
    # What the frames that solved looked like.
    for n in lines:
        path = f"{tmp}/{n}/auto.txt"
        if os.path.exists(path):
            text = open(path).read().splitlines()
            for row in text:
                k, *v = row.split()
                stats = globals().setdefault("stats", {})
                if k == "cast":
                    stats["cast fitted"] = stats.get("cast fitted", 0) + (v[0] != "0")
                else:
                    stats[k + " solved"] = stats.get(k + " solved", 0) + (v[0] != "error")
    print(f"{at + len(lines)}/{len(cases)} frames={frames} identical={identical} rejected={len(rejected)}", flush=True)
shutil.rmtree(tmp, ignore_errors=True)
os.remove(tmp + ".txt")
print(f"SUM auto: {len(cases)} cases, {frames} compared, {identical} identical, {len(rejected)} rejected by Rust; {globals().get('stats')}")
for x in rejected[:8]:
    print(x[:160])
