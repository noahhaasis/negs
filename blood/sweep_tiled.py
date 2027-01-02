"""Random tiled renders: the Rust tiled export's loop (examples/blood_tiles
`tiled`) against Blood (sweep-tiled).

    python3 -I blood/sweep_tiled.py <count> <seed> [big]

Run from the worktree root. Batches are deleted after comparing.
"""
import os, re, shutil, subprocess, sys, time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import sweep_tiles as base

r, u = base.r, base.u
RUST, BLOOD = base.RUST, base.BLOOD
TMP = f"/tmp/tilesweep/tiled-{os.getpid()}"


def three(a, b):
    return ",".join(str(u(a, b)) for _ in range(3))


def options(count, seed, big):
    r.seed(seed)
    film, paper = base.stocks()
    onoff = lambda: r.choice([0, 1])
    on = lambda: r.choice([1, 1, 1, 0])
    extra = {
        "scan_film": onoff, "cctf_in": onoff, "cctf_out": onoff, "elut": onoff, "slut": onoff,
        "pg": on, "pg_percent": lambda: r.choice([u(0.01, 0.3), 0]), "pg_roughness": lambda: u(0, 1),
        "pg_blur": lambda: r.choice([0, u(0, 4)]),
        "fg": on, "fg_percent": lambda: u(0.01, 0.3), "fg_blur": lambda: r.choice([0, u(0, 4)]),
        "gr": on, "grain": lambda: r.choice([1, 0, u(0, 2)]), "luma": lambda: r.choice([0, 1, u(0, 1)]),
        "clump_range": lambda: u(1, 17), "g_clumping": lambda: r.choice([0, u(0, 1.2)]),
        "g_sparkle": lambda: r.choice([0, u(0, 1)]), "micro": lambda: f"{u(0, 8)},{u(0, 400)}",
        "g_blur": lambda: r.choice([0, u(0, 2), u(3, 8)]), "g_mult_usm_sigma": lambda: r.choice([0, u(0, 3)]),
        "g_mult_usm_amount": lambda: r.choice([0, u(0, 2)]), "g_blur_dye_clouds_um": lambda: r.choice([0, u(0, 6)]),
        "rms": lambda: three(0, 40), "unif": lambda: three(0, 1), "dmin": lambda: three(0, 0.2),
        "hal": on, "boost_ev": lambda: r.choice([0, u(0, 4)]), "halation_amount": lambda: u(0, 2),
        "scatter_amount": lambda: u(0, 1), "halation_spatial_scale": lambda: u(0.1, 3),
        "dir": on, "diffusion_size_um": lambda: r.choice([0, u(0, 60)]), "edf": onoff, "cdf": onoff,
        "lens_um": lambda: u(0, 40), "preflash": lambda: r.choice([0, u(0.001, 1.5)]),
        "pe": lambda: u(0.2, 3), "ev": lambda: u(-3, 3), "auto": onoff,
        "scan_blur": lambda: r.choice([0, u(0, 2), u(3, 6)]), "usm": lambda: u(0, 2), "chroma": lambda: u(0, 1),
        "chroma_radius": lambda: u(1, 120), "white": onoff, "black": onoff, "format": lambda: r.choice([8, 35, 60, u(5, 100)]),
        "xev": lambda: u(-2, 2), "hl": lambda: u(-90, 60), "sh": lambda: u(-60, 60), "co": lambda: u(-40, 40),
        "li": lambda: u(-20, 20), "ga": lambda: u(-20, 20), "cb": lambda: u(-40, 40), "sa": lambda: u(-40, 40),
        "md": lambda: u(-40, 40),
        "pbr": lambda: u(-30, 30), "pco": lambda: u(-30, 30), "pwh": lambda: u(-30, 30), "pbl": lambda: u(-30, 30),
        "psa": lambda: u(-30, 30),
        "uf": lambda: r.choice([1, u(0.6, 1.6)]), "long": lambda: r.randint(100, 1000),
        "ps": lambda: r.choice([1, u(0.05, 1)]),
        "in": lambda: r.choice(["sRGB", "DCI-P3", "Display_P3", "Adobe_RGB_(1998)", "ITU-R_BT.2020",
                                 "ProPhoto_RGB", "ACES2065-1", "ACEScg", "DaVinci_Wide_Gamut", "V-Gamut"]),
        "out": lambda: r.choice(["sRGB", "Display_P3", "ProPhoto_RGB"]),
    }
    out = []
    for i in range(count):
        f, p = r.choice(film), r.choice(paper)
        shape = r.random()
        if big:
            w, h, target = r.randint(1500, 2600), r.randint(1000, 1800), r.randint(400_000, 1_500_000)
        elif shape < 0.08:
            w, h, target = r.randint(1, 60), r.randint(1, 60), r.choice([16_000_000, 1, 500])
        elif shape < 0.2:
            w, h, target = r.randint(500, 1400), r.randint(1, 80), r.randint(1, 40_000)
            if r.random() < 0.5:
                w, h = h, w
        else:
            w, h, target = r.randint(260, 800), r.randint(200, 600), r.randint(40_000, 200_000)
        halo = r.choice([512, 512, 256, 64, 16, 0, r.randint(0, 300)])
        line = [f"film={f}", f"paper={p}", f"w={w}", f"h={h}", f"scene={r.randint(1, 10**9)}",
                f"target={target}", f"halo={halo}"]
        if r.random() < 0.06:
            line.append("kind=" + r.choice(["nan", "inf", "huge", "negative", "black"]))
        for k in r.sample(list(extra), r.randint(0, 10)):
            line.append(f"{k}={extra[k]()}")
        if r.random() < 0.3:
            line.append(base.dodge())
        line += base.lab_or_convert()
        out.append(" ".join(line))
    return out


def main():
    count, seed = int(sys.argv[1]), int(sys.argv[2])
    big = len(sys.argv) > 3 and sys.argv[3] == "big"
    cases = options(count, seed, big)
    step = 5 if big else 25
    compared, rejected, problems, renders = 0, [], [], []
    tiles, many, two_pass, grid_differs = 0, 0, 0, []
    start = time.time()
    for at in range(0, len(cases), step):
        shutil.rmtree(TMP, ignore_errors=True)
        os.makedirs(TMP)
        lines = {f"t{at + i}": c for i, c in enumerate(cases[at:at + step])}
        listing = TMP + ".txt"
        open(listing, "w").write("".join(f"{n} {c}\n" for n, c in lines.items()))
        rs = subprocess.run([RUST, "tiled", listing, "data", TMP], capture_output=True, text=True)
        if rs.returncode:
            shutil.copy(listing, f"/tmp/tilesweep/failed-rust-{seed}-{at}.txt")
            sys.exit(f"rust failed: {rs.stderr[-2000:]}")
        refused = dict(re.findall(r"^RUSTERR (\S+): (.*)$", rs.stdout, re.M))
        grids = {}
        for name, cols, rows, halo, sums in re.findall(r"^GRID (\S+) (\d+) (\d+) halo (\d+) sums (\d)", rs.stdout, re.M):
            grids[name] = (cols, rows, halo)
            tiles += int(cols) * int(rows)
            many += int(cols) * int(rows) > 1
            two_pass += int(sums)
        for name, why in refused.items():
            rejected.append((name, lines[name][:200], why, rs.stderr[-400:]))
        kept = "".join(f"{n} {c}\n" for n, c in lines.items() if n not in refused)
        open(listing, "w").write(kept)
        bl = subprocess.run([BLOOD, "sweep-tiled", listing, "data", TMP], capture_output=True, text=True)
        if bl.returncode:
            keep = f"/tmp/tilesweep/failed-{seed}-{at}.txt"
            shutil.copy(listing, keep)
            done = set(re.findall(r"^RENDER (\S+):", bl.stdout, re.M))
            left = [n for n in lines if n not in refused and n not in done]
            sys.exit(f"blood failed ({bl.returncode}) on {left[:1]} (list {keep}):\n{bl.stdout[-500:]}\n{bl.stderr[-1500:]}")
        for name, cols, rows, halo in re.findall(r"^GRID (\S+) (\d+) (\d+) halo (\d+)", bl.stdout, re.M):
            if grids.get(name) != (cols, rows, halo):
                grid_differs.append((name, grids.get(name), (cols, rows, halo), lines[name]))
        for line in bl.stdout.splitlines():
            m = re.match(r"RENDER (\S+): (\d+) values, (\d+) differ, max abs (\S+), max ulp (\d+)", line)
            if m:
                compared += 1
                renders.append((float(m[4]), int(m[5]), int(m[3]), int(m[2]), m[1], lines[m[1]]))
        shutil.rmtree(TMP)
        os.remove(listing)
        print(f"{at + len(lines)}/{len(cases)} compared={compared} identical={sum(x[2] == 0 for x in renders)} "
              f"rejected={len(rejected)} {time.time() - start:.0f}s", flush=True)
    renders.sort(key=lambda x: x[2], reverse=True)
    out_of = [x for x in renders if not (x[0] <= 1e-6 or x[1] <= 4)]
    print(f"TILED: {len(renders)}, {sum(x[2] == 0 for x in renders)} bit-identical, {len(out_of)} beyond 1e-6 and 4 ulp, "
          f"{sum(x[2] for x in renders)} of {sum(x[3] for x in renders)} values differ, "
          f"max abs {max([x[0] for x in renders], default=0)}, max ulp {max([x[1] for x in renders], default=0)}")
    print(f"{tiles} tiles, {many} renders of more than one, {two_pass} with a grain first pass, "
          f"{len(grid_differs)} grids differ")
    for row in grid_differs[:5]:
        print("  grid", row[:3], row[3][:250])
    for row in (out_of or renders)[:8]:
        if row[2]:
            print("  worst", row[:5], row[5][:400])
    for row in rejected[:8]:
        print("REJ", row)


if __name__ == "__main__":
    main()
