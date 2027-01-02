"""Random repairs and source searches: Rust (blood_tiles heal) against Blood.

    python3 -I blood-wip/tiles/sweep_heal.py <count> <seed> [big]

Run from the worktree root. Batches are deleted after comparing.
"""
import os, random, re, shutil, subprocess, sys, time

RUST = "target/release/examples/blood_tiles"
BLOOD = "blood/build/spektra"
TMP = f"/tmp/tilesweep/heal-{os.getpid()}"
r = random.Random()


def u(a, b, digits=4):
    return round(r.uniform(a, b), digits)


def path(radius):
    n = r.choice([1, 1, 2, r.randint(2, 8), r.randint(2, 30)])
    x, y = u(-0.1, 1.1), u(-0.1, 1.1)
    out = []
    for _ in range(n):
        out += [x, y]
        x = round(min(1.5, max(-0.5, x + u(-0.08, 0.08))), 4)
        y = round(min(1.5, max(-0.5, y + u(-0.08, 0.08))), 4)
    return n, out


def radius(big):
    return r.choice([u(0.002, 0.01, 5), u(0.005, 0.04, 5), u(0.02, 0.1, 5), 0.1 if r.random() < 0.3 else u(0.001, 0.02, 5)])


def options(count, seed, big):
    r.seed(seed)
    out = []
    for i in range(count):
        if big:
            w, h = r.randint(600, 1800), r.randint(400, 1300)
        else:
            w, h = r.randint(8, 420), r.randint(8, 300)
            if r.random() < 0.05:
                w, h = r.choice([(1, 1), (5, 3), (17, 400), (400, 17), (600, 40), (1100, 70)])
        line = [f"w={w}", f"h={h}", f"scene={r.randint(1, 10**9)}"]
        if r.random() < 0.12:
            line.append("kind=" + r.choice(["nan", "inf", "huge", "negative", "black", "denorm"]))
        reps = r.choice([1, 1, 2, 3])
        v = [reps]
        for _ in range(reps):
            rad = radius(big)
            n, pts = path(rad)
            v += [rad, u(-0.6, 0.6), u(-0.6, 0.6), n] + pts
        line.append("repairs=" + ",".join(map(str, v)))
        if r.random() < 0.7:
            rad = radius(big)
            n, pts = path(rad)
            line.append("find=" + ",".join(map(str, [r.randint(1, 8), rad] + pts)))
        out.append(" ".join(line))
    return out


def main():
    count, seed = int(sys.argv[1]), int(sys.argv[2])
    big = len(sys.argv) > 3 and sys.argv[3] == "big"
    cases = options(count, seed, big)
    step = 8 if big else 50
    heals, finds, rejected, problems = [], [], [], []
    start = time.time()
    for at in range(0, len(cases), step):
        shutil.rmtree(TMP, ignore_errors=True)
        os.makedirs(TMP)
        lines = {f"h{at + i}": c for i, c in enumerate(cases[at:at + step])}
        listing = TMP + ".txt"
        open(listing, "w").write("".join(f"{n} {c}\n" for n, c in lines.items()))
        rs = subprocess.run([RUST, "heal", listing, TMP], capture_output=True, text=True)
        if rs.returncode:
            sys.exit(f"rust failed: {rs.stderr[-2000:]}")
        refused = dict(re.findall(r"^RUSTERR (\S+): (.*)$", rs.stdout, re.M))
        for name, why in refused.items():
            rejected.append((name, lines[name][:200], why, rs.stderr[-300:]))
        open(listing, "w").write("".join(f"{n} {c}\n" for n, c in lines.items() if n not in refused))
        bl = subprocess.run([BLOOD, "sweep-heal", listing, TMP], capture_output=True, text=True)
        if bl.returncode:
            keep = f"/tmp/tilesweep/failed-heal-{seed}-{at}.txt"
            shutil.copy(listing, keep)
            done = set(re.findall(r"^HEAL (\S+):", bl.stdout, re.M))
            left = [n for n in lines if n not in refused and n not in done]
            sys.exit(f"blood failed ({bl.returncode}) on {left[:1]} (list {keep}):\n{bl.stdout[-600:]}\n{bl.stderr[-1500:]}")
        for line in bl.stdout.splitlines():
            m = re.match(r"HEAL (\S+): (\d+) values, (\d+) differ, max abs (\S+), max ulp (\d+), changed (\d+)", line)
            if m:
                heals.append((int(m[3]), float(m[4]), int(m[5]), int(m[2]), int(m[6]), m[1], lines[m[1]]))
                continue
            m = re.match(r"FIND (\S+): (\d+) places, (\d+) in Rust, (\d+) values differ", line)
            if m:
                finds.append((int(m[4]), int(m[2]), int(m[3]), m[1], lines[m[1]]))
        shutil.rmtree(TMP)
        os.remove(listing)
        print(f"{at + len(lines)}/{len(cases)} heal={len(heals)} identical={sum(x[0] == 0 for x in heals)} "
              f"find={len(finds)} identical={sum(x[0] == 0 for x in finds)} rejected={len(rejected)} {time.time() - start:.0f}s", flush=True)
    bad = [x for x in heals if x[0]]
    print(f"HEAL: {len(heals)} cases, {len(heals) - len(bad)} bit-identical, {sum(x[0] for x in heals)} of {sum(x[3] for x in heals)} values differ, "
          f"max abs {max([x[1] for x in heals], default=0)}, max ulp {max([x[2] for x in heals], default=0)}; "
          f"{sum(x[4] > 0 for x in heals)} cases changed pixels")
    badf = [x for x in finds if x[0]]
    print(f"FIND: {len(finds)} searches, {len(finds) - len(badf)} identical, {sum(x[2] for x in finds)} places in Rust, "
          f"{sum(x[2] > 0 for x in finds)} searches with places")
    for row in bad[:6]:
        print("  BAD", row[:6], row[6][:300])
    for row in badf[:6]:
        print("  BADFIND", row[:4], row[4][:400])
    for row in rejected[:5]:
        print("REJ", row)


if __name__ == "__main__":
    main()
