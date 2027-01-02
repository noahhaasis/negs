"""Broad calibration sweep: Rust (examples/blood_sweep) against Blood (sweep-calib).

    python3 -I blood/sweep.py pairs|options [count] [seed]

Run from the worktree root. Cases go through both sides in batches whose
references are deleted right after comparing, so the disk holds ~200 MB at most.
"""
import glob, json, os, random, re, shutil, subprocess, sys, time

RUST = "target/release/examples/blood_sweep"
BLOOD = "blood/build/spektra"
TMP = f"/tmp/calibsweep/batch-{os.getpid()}"


def stocks():
    film, paper, times = [], [], {}
    for path in sorted(glob.glob("data/profiles/*.json")):
        name = os.path.basename(path)[:-5]
        d = json.load(open(path))
        (film if d["info"]["stage"] == "filming" else paper).append(name)
        t = d["data"].get("development_time")
        if t and len(t) > 1:
            times[name] = t
    return film, paper, times


def pairs():
    film, paper, times = stocks()
    out = [f"film={f} paper={p}" for f in film for p in paper]
    out += [f"film={f} scan_film=1" for f in film]
    for stock, ts in times.items():
        key = "dev" if stock in film else "pdev"
        role = "film" if stock in film else "paper"
        # Every listed time, one between two of them, and one past each end.
        for t in ts + [(ts[0] + ts[1]) / 2, ts[0] - 1.0, ts[-1] + 1.5]:
            out.append(f"{role}={stock} {key}={t}")
    return out


SPACES = ["sRGB", "DCI-P3", "Display_P3", "Adobe_RGB_(1998)", "ITU-R_BT.2020",
          "ProPhoto_RGB", "ACES2065-1", "ACEScg", "DaVinci_Wide_Gamut", "V-Gamut"]
ILLUM = ["TH-KG3", "TH-KG3-L", "D50", "D55", "D65", "T", "K75P", "BB3200", "BB2856", "BB5500"]
BOOLS = ["scan_film", "window", "cat16", "direct", "guard", "neutral_db", "preview",
         "auto", "comp", "norm", "white", "black"]


def options(count, seed):
    film, paper, times = stocks()
    r = random.Random(seed)
    u = lambda a, b: round(r.uniform(a, b), r.choice([1, 2, 3, 6]))
    choice = {
        "in": lambda: r.choice(SPACES),
        "out": lambda: r.choice(SPACES),
        "method": lambda: r.choice(["hanatos2025", "arctic2026beta04", "mallett2019", "athanor2027"]),
        "ig": lambda: r.choice(["off", "xy"]),
        "boundary": lambda: r.choice(["locus", "inscribed_hull"]),
        "center": lambda: r.choice(["reference", "D65"]),
        "detail": lambda: u(0.5, 40),
        "iknee": lambda: round(r.uniform(0.0, 0.94), 3),
        "og": lambda: r.choice(["off", "aces", "oklch", "oklrab", "cam16ucs"]),
        "lightness": lambda: 0,
        "filter": lambda: r.choice(["none", "hoya_x0", "hoya_x1", "hoya_y2", "hoya_ya3", "hoya_r1"]),
        "ev": lambda: u(-4, 4),
        "meter": lambda: r.choice(["average", "median", "center_weighted", "partial",
                                   "matrix", "multi_zone", "highlight_weighted"]),
        "format": lambda: u(8, 120),
        "illum": lambda: r.choice(ILLUM),
        "mshift": lambda: u(-60, 60),
        "yshift": lambda: u(-60, 60),
        "cn": lambda: u(0, 80),
        "mn": lambda: u(0, 120),
        "yn": lambda: u(0, 120),
        "preflash": lambda: r.choice([0, u(0.001, 1.5)]),
        "preflash_m": lambda: u(-40, 40),
        "preflash_y": lambda: u(-40, 40),
        "wlevel": lambda: u(0.7, 1.1),
        "blevel": lambda: u(0.0, 0.2),
        "scan_blur": lambda: u(0, 3),
        "usm": lambda: u(0, 2),
        "chroma": lambda: u(0, 1),
        "chroma_radius": lambda: u(1, 60),
        "grain": lambda: u(0, 3),
        "luma": lambda: u(0, 2),
        "clump_range": lambda: u(0, 3),
        "morph": lambda: u(0.6, 1.6),
        "exhaust": lambda: u(0, 1),
        "pmorph": lambda: u(0.6, 1.6),
        "dir_amount": lambda: u(0, 2),
        "base_scale": lambda: u(0, 2),
        "tilt": lambda: u(-1, 1),
        "base_cyan": lambda: u(-1, 1),
        "pbase_scale": lambda: u(0, 2),
        "pbase_yellow": lambda: u(-1, 1),
    }
    onoff = lambda: r.choice([0, 1])
    arr = lambda n, a, b: ",".join(str(u(a, b)) for _ in range(n))
    for key in ["cctf_in", "cctf_out", "elut", "slut", "cdf", "edf", "fg", "pg", "hal", "renorm",
                "dir", "gr", "base_on", "pbase_on", "fm", "pm"]:
        choice[key] = onoff
    choice.update({"lens_um": lambda: u(0, 30), "pe": lambda: u(0.2, 3), "lutres": lambda: r.randint(2, 33)})
    for pre in ["cdf", "edf"]:
        choice[pre + "_family"] = lambda: r.choice(["black_pro_mist", "glimmerglass", "pro_mist", "cinebloom"])
        for n in ["strength", "spatial_scale", "halo_warmth", "core_intensity", "core_size",
                  "halo_intensity", "halo_size", "bloom_intensity", "bloom_size"]:
            choice[pre + "_" + n] = lambda: u(0, 2)
    for pre in ["fg", "pg"]:
        for n in ["percent", "roughness", "blur"]:
            choice[pre + "_" + n] = lambda: u(0, 1)
    for n in ["scatter_amount", "scatter_spatial_scale", "halation_amount", "halation_spatial_scale",
              "inhibition_samelayer", "inhibition_interlayer", "g_blur", "g_mult_usm_sigma",
              "g_mult_usm_amount", "g_blur_dye_clouds_um", "decay", "base_magenta", "base_yellow",
              "pbase_cyan", "pbase_magenta", "boost_range"]:
        choice[n] = lambda: u(0, 2)
    for n in ["scatter_core_um", "scatter_tail_um"]:
        choice[n] = lambda: arr(3, 0.1, 30)
    choice.update({
        "scatter_tail_weight": lambda: arr(3, 0, 1), "boost_ev": lambda: u(0, 4), "protect_ev": lambda: u(0, 8),
        "strength": lambda: arr(3, 0, 0.2), "sigma": lambda: arr(3, 1, 200), "bounces": lambda: r.randint(1, 6),
        "diffusion_size_um": lambda: u(0, 60), "diffusion_tail_um": lambda: u(0, 500),
        "diffusion_tail_weight": lambda: u(0, 0.5), "gsame": lambda: arr(3, 0, 1),
        "gr_to_gb": lambda: arr(2, 0, 1), "gg_to_rb": lambda: arr(2, 0, 1), "gb_to_rg": lambda: arr(2, 0, 1),
        "kd": lambda: arr(3, 0, 3), "kr": lambda: arr(3, 0, 3),
        "rms": lambda: arr(3, 2, 30), "dmin": lambda: arr(3, 0, 0.3), "unif": lambda: arr(3, 0.8, 1),
        "scales": lambda: arr(3, 0.3, 4), "g_clumping": lambda: u(0, 100), "g_sparkle": lambda: u(0, 100),
        "micro": lambda: arr(2, 0.05, 60),
        "oknee": lambda: f"{u(0, 0.99)},{u(0.5, 1.5)},{u(0.5, 3)}",
        "light": lambda: f"{u(0, 0.99)},{u(0.5, 1.5)},{u(0.5, 3)}",
        "iknee3": lambda: f"{u(0, 0.99)},{u(0.5, 1.5)},{u(0.5, 3)}",
    })
    for pre in ["fm", "pm"]:
        for n in ["gamma_factor", "gamma_factor_fast", "gamma_factor_slow", "gamma_factor_red",
                  "gamma_factor_green", "gamma_factor_blue"]:
            choice[pre + "_" + n] = lambda: u(0.6, 1.6)
        choice[pre + "_developer_exhaustion"] = lambda: u(0, 1)
    for key in BOOLS:
        choice[key] = lambda: r.choice([0, 1])
    keys = list(choice)
    out = []
    for _ in range(count):
        f, p = r.choice(film), r.choice(paper)
        line = [f"film={f}", f"paper={p}", f"w={r.randint(2, 96)}", f"h={r.randint(2, 64)}"]
        for k in r.sample(keys, r.randint(3, 40)):
            line.append(f"{k}={choice[k]()}")
        if f in times and r.random() < 0.6:
            line.append(f"dev={u(times[f][0] - 1, times[f][-1] + 1)}")
        if p in times and r.random() < 0.6:
            line.append(f"pdev={u(times[p][0] - 0.5, times[p][-1] + 1)}")
        out.append(" ".join(line))
    return out


def main():
    mode = sys.argv[1]
    cases = pairs() if mode == "pairs" else options(int(sys.argv[2]), int(sys.argv[3]))
    keys = values = differ = 0
    worst = 0.0
    compared = exact = 0
    rejected, problems = [], []
    bad = []
    renders = []
    start = time.time()
    for at in range(0, len(cases), 100):
        shutil.rmtree(TMP, ignore_errors=True)
        os.makedirs(TMP)
        lines = {f"c{at + i}": c for i, c in enumerate(cases[at:at + 100])}
        listing = TMP + ".txt"
        open(listing, "w").write("".join(f"{n} {c}\n" for n, c in lines.items()))
        rs = subprocess.run([RUST, listing, "data", TMP], capture_output=True, text=True)
        if rs.returncode:
            sys.exit(f"rust failed: {rs.stderr[-2000:]}")
        refused = dict(re.findall(r"^RUSTERR (\S+): (.*)$", rs.stdout, re.M))
        for name, why in refused.items():
            rejected.append((name, lines[name], why))
        kept = "".join(f"{n} {c}\n" for n, c in lines.items() if n not in refused)
        open(listing, "w").write(kept)
        bl = subprocess.run([BLOOD, "sweep-calib", listing, "data", TMP], capture_output=True, text=True)
        if bl.returncode:
            sys.exit(f"blood failed ({bl.returncode}) after:\n{bl.stdout[-1500:]}\n{bl.stderr[-1500:]}")
        for line in bl.stdout.splitlines():
            m = re.match(r"TOTAL (\S+): (\d+) keys, (\d+) values, (\d+) differ, worst rel (\S+), (\d+) problems", line)
            if m:
                compared += 1
                keys += int(m[2]); values += int(m[3]); differ += int(m[4])
                worst = max(worst, float(m[5]))
                if int(m[4]) == 0 and int(m[6]) == 0:
                    exact += 1
                else:
                    bad.append((m[1], lines[m[1]], int(m[4]), float(m[5]), int(m[6])))
                continue
            m = re.match(r"RENDER (\S+): (\d+) values, (\d+) differ, max abs (\S+), max ulp (\d+)", line)
            if m:
                renders.append((float(m[4]), int(m[5]), int(m[3]), int(m[2]), lines[m[1]]))
            elif len(problems) < 60:
                problems.append(line)
        shutil.rmtree(TMP)
        os.remove(listing)
        print(f"{at + len(lines)}/{len(cases)} compared={compared} exact={exact} "
              f"rejected={len(rejected)} bad={len(bad)} {time.time() - start:.0f}s", flush=True)
    print(f"SUM {mode}: {len(cases)} cases, {compared} compared, {exact} exact, {len(rejected)} rejected by Rust, "
          f"{keys} keys, {values} values, {differ} values differ, worst rel {worst}")
    renders.sort(key=lambda r: r[0] if r[0] == r[0] else 9e9, reverse=True)
    out_of = [r for r in renders if not (r[0] <= 1e-6 or r[1] <= 4)]
    print(f"RENDERS: {len(renders)}, {sum(r[2] == 0 for r in renders)} bit-identical, {len(out_of)} beyond 1e-6 and 4 ulp, "
          f"{sum(r[2] for r in renders)} of {sum(r[3] for r in renders)} values differ")
    for row in renders[:12]:
        if row[2]:
            print("  render", row)
    for row in bad[:25]:
        print("BAD", row)
    for row in problems:
        print("  ", row)
    for row in rejected[:12]:
        print("REJ", row)


if __name__ == "__main__":
    main()
