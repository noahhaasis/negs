"""Random whole renders with dodge and burn: Rust (examples/blood_tiles) against
Blood (sweep-calib).

    python3 -I blood/sweep_tiles.py <count> <seed> [big]

Run from the worktree root. Batches are deleted after comparing.
"""
import glob, json, os, random, re, shutil, subprocess, sys, time

RUST = "target/release/examples/blood_tiles"
BLOOD = "blood/build/spektra"
TMP = f"/tmp/tilesweep/batch-{os.getpid()}"

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from sweep_lab import lab_keys

r = random.Random()


def u(a, b, digits=None):
    return round(r.uniform(a, b), digits if digits is not None else r.choice([2, 3, 6]))


def stocks():
    film, paper = [], []
    for path in sorted(glob.glob("data/profiles/*.json")):
        d = json.load(open(path))
        (film if d["info"]["stage"] == "filming" else paper).append(os.path.basename(path)[:-5])
    return film, paper


def point(lo=-0.2, hi=1.2):
    return [u(lo, hi), u(lo, hi)]


def stroke():
    radius = r.choice([u(0.001, 0.02, 4), u(0.02, 0.25, 4), 0.25])
    softness = r.choice([0.0, 1.0, u(0, 1)])
    erase = 1 if r.random() < 0.2 else 0
    n = r.choice([1, 2, r.randint(2, 12), r.randint(2, 40)])
    at = point(-0.1, 1.1)
    points = []
    for _ in range(n):
        points += at
        at = [round(min(1.5, max(-0.5, at[0] + u(-0.15, 0.15))), 4), round(min(1.5, max(-0.5, at[1] + u(-0.15, 0.15))), 4)]
    return [radius, softness, erase, n] + points


def adjustment():
    stops = r.choice([u(-2, 2), u(-2, 2), 2.0, -2.0, 0.0 if r.random() < 0.3 else 0.5])
    on = 0 if r.random() < 0.05 else 1
    print_ = 0 if r.random() < 0.05 else 1
    edges = 1 if r.random() < 0.6 else 0
    kind = r.choice([0, 0, 0, 1, 2])
    head = [stops, on, print_, edges, kind]
    if kind == 0:
        n = r.choice([1, 1, 2, r.randint(1, 6)])
        out = head + [n]
        for _ in range(n):
            out += stroke()
        return out
    if kind == 1:
        a = point(-1, 2)
        b = a if r.random() < 0.05 else point(-1, 2)
        return head + a + b
    softness = r.choice([0.0, 1.0, u(0, 1), 0.985])
    return head + point(-0.3, 1.3) + [u(0.001, 4) if r.random() < 0.2 else u(0.02, 0.6), u(0.02, 0.6)] + [u(-360, 360), softness, r.randint(0, 1)]


def dodge():
    n = r.choice([1, 1, 2, 3, r.randint(1, 6)])
    out = [n]
    for _ in range(n):
        out += adjustment()
    return "dodge=" + ",".join(str(x) for x in out)


def lab_or_convert():
    """A lab scanner for a third of the cases, a converted negative for a
    quarter."""
    keys = lab_keys(r, u) if r.random() < 0.35 else []
    if r.random() < 0.25:
        keys.append("route=1")
        choice = {
            "cv_illum": lambda: r.choice(["D50", "D55", "D65", "T", "K75P", "TH-KG3", "BB3200"]),
            "cv_ev": lambda: u(-3, 3), "cv_cast": lambda: u(-0.2, 1.3),
        }
        for k in r.sample(list(choice), r.randint(0, 3)):
            keys.append(f"{k}={choice[k]()}")
    return keys


def options(count, seed, big):
    r.seed(seed)
    film, paper = stocks()
    onoff = lambda: r.choice([0, 1])
    extra = {
        "scan_film": onoff, "cctf_in": onoff, "cctf_out": onoff, "elut": onoff, "slut": onoff,
        "pg": onoff, "fg": onoff, "gr": onoff, "hal": onoff, "dir": onoff, "edf": onoff, "cdf": onoff,
        "preflash": lambda: r.choice([0, u(0.001, 1.5)]),
        "pe": lambda: u(0.2, 3), "ev": lambda: u(-3, 3), "auto": onoff,
        "scan_blur": lambda: u(0, 2), "usm": lambda: u(0, 2), "chroma": lambda: u(0, 1),
        "white": onoff, "black": onoff,
        "xev": lambda: u(-2, 2), "hl": lambda: u(-1, 1), "sh": lambda: u(-1, 1), "co": lambda: u(-1, 1),
        "uf": lambda: r.choice([1, u(0.5, 2)]), "long": lambda: r.randint(8, 200),
        "ps": lambda: r.choice([1, u(0.05, 1)]),
        "in": lambda: r.choice(["sRGB", "DCI-P3", "Display_P3", "Adobe_RGB_(1998)", "ITU-R_BT.2020",
                                 "ProPhoto_RGB", "ACES2065-1", "ACEScg", "DaVinci_Wide_Gamut", "V-Gamut"]),
        "out": lambda: r.choice(["sRGB", "Display_P3", "ProPhoto_RGB"]),
    }
    out = []
    for i in range(count):
        f, p = r.choice(film), r.choice(paper)
        w, h = (r.randint(200, 1400), r.randint(150, 900)) if big else (r.randint(1, 160), r.randint(1, 120))
        if not big and r.random() < 0.06:
            w, h = r.choice([(1, 1), (5, 3), (17, 400), (400, 17), (1, 90), (90, 1)])
        line = [f"film={f}", f"paper={p}", f"w={w}", f"h={h}", f"scene={r.randint(1, 10**9)}"]
        if r.random() < 0.08:
            line.append("kind=" + r.choice(["nan", "inf", "huge", "negative", "black"]))
        for k in r.sample(list(extra), r.randint(0, 8)):
            line.append(f"{k}={extra[k]()}")
        line.append(dodge())
        line += lab_or_convert()
        out.append(" ".join(line))
    return out


def main():
    count, seed = int(sys.argv[1]), int(sys.argv[2])
    big = len(sys.argv) > 3 and sys.argv[3] == "big"
    cases = options(count, seed, big)
    step = 10 if big else 60
    compared, rejected, problems, renders = 0, [], [], []
    start = time.time()
    for at in range(0, len(cases), step):
        shutil.rmtree(TMP, ignore_errors=True)
        os.makedirs(TMP)
        lines = {f"c{at + i}": c for i, c in enumerate(cases[at:at + step])}
        listing = TMP + ".txt"
        open(listing, "w").write("".join(f"{n} {c}\n" for n, c in lines.items()))
        rs = subprocess.run([RUST, "renders", listing, "data", TMP], capture_output=True, text=True)
        if rs.returncode:
            sys.exit(f"rust failed: {rs.stderr[-2000:]}")
        refused = dict(re.findall(r"^RUSTERR (\S+): (.*)$", rs.stdout, re.M))
        for name, why in refused.items():
            rejected.append((name, lines[name][:200], why, rs.stderr[-600:]))
        kept = "".join(f"{n} {c}\n" for n, c in lines.items() if n not in refused)
        open(listing, "w").write(kept)
        bl = subprocess.run([BLOOD, "sweep-calib", listing, "data", TMP], capture_output=True, text=True)
        if bl.returncode:
            keep = f"/tmp/tilesweep/failed-{seed}-{at}.txt"
            shutil.copy(listing, keep)
            done = set(re.findall(r"^RENDER (\S+):", bl.stdout, re.M))
            left = [n for n in lines if n not in refused and n not in done]
            sys.exit(f"blood failed ({bl.returncode}) on {left[:1]} (list {keep}):\n{bl.stdout[-800:]}\n{bl.stderr[-1500:]}")
        for line in bl.stdout.splitlines():
            m = re.match(r"RENDER (\S+): (\d+) values, (\d+) differ, max abs (\S+), max ulp (\d+)", line)
            if m:
                compared += 1
                renders.append((float(m[4]), int(m[5]), int(m[3]), int(m[2]), m[1], lines[m[1]]))
            elif line.startswith("BLOODERR") and len(problems) < 30:
                problems.append(line)
        shutil.rmtree(TMP)
        os.remove(listing)
        print(f"{at + len(lines)}/{len(cases)} compared={compared} identical={sum(x[2] == 0 for x in renders)} "
              f"rejected={len(rejected)} {time.time() - start:.0f}s", flush=True)
    renders.sort(key=lambda x: x[2], reverse=True)
    out_of = [x for x in renders if not (x[0] <= 1e-6 or x[1] <= 4)]
    print(f"RENDERS: {len(renders)}, {sum(x[2] == 0 for x in renders)} bit-identical, {len(out_of)} beyond 1e-6 and 4 ulp, "
          f"{sum(x[2] for x in renders)} of {sum(x[3] for x in renders)} values differ, "
          f"max abs {max([x[0] for x in renders], default=0)}, max ulp {max([x[1] for x in renders], default=0)}")
    for row in (out_of or renders)[:8]:
        if row[2]:
            print("  worst", row[:5], row[5][:300])
    for row in problems[:10]:
        print("  ", row)
    for row in rejected[:6]:
        print("REJ", row)


if __name__ == "__main__":
    main()
