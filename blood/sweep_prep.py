"""Sweep of everything around the film simulation: Rust (examples/blood_prep)
against Blood (check-prep, sweep-prep).

    python3 -I blood/sweep_prep.py stages|edges|renders [count] [seed]

Run from the worktree root. References are made per batch and deleted right
after comparing.
"""
import os, random, re, shutil, subprocess, sys

sys.path.insert(0, "blood")
import sweep  # the calibration sweep's random settings

RUST = "target/release/examples/blood_prep"
BLOOD = "blood/build/spektra"
TMP = f"blood/refs/prep/batch-{os.getpid()}"

BATCH = 40
SPACES = sweep.SPACES
PREP = ["xev", "hl", "sh", "co", "li", "ga", "cb", "sa", "md"]
POST = ["pbr", "pco", "pwh", "pbl", "psa"]


def prep_keys(r, only=None):
    """A random subset of the Prep sliders, ends and zero included."""
    pick = r.random()
    if pick < 0.12:
        keys = ["xev"]
    elif pick < 0.24:
        keys = ["hl"]
    elif pick < 0.3:
        keys = PREP
    else:
        keys = r.sample(PREP, r.randint(1, 9))
    out = []
    for k in keys:
        lo, hi = {"xev": (-3, 3), "hl": (-180, 100)}.get(k, (-100, 100))
        v = r.choice([lo, hi, 0, round(r.uniform(lo, hi), r.choice([0, 1, 3, 6]))]) if r.random() < 0.3 \
            else round(r.uniform(lo, hi), r.choice([1, 3, 6]))
        out.append(f"{k}={v}")
    return out


def post_keys(r):
    out = []
    for k in r.sample(POST, r.randint(1, 5)):
        v = r.choice([-100, 100, 0]) if r.random() < 0.15 else round(r.uniform(-100, 100), r.choice([0, 2, 5]))
        out.append(f"{k}={v}")
    return out


def matrix(r):
    m = [round((1.0 if i % 4 == 0 else 0.0) + r.uniform(-0.6, 0.6) * (1.0 if i % 4 == 0 else 0.3), 6) for i in range(9)]
    return ",".join(str(v) for v in m)


def size(r, big=False):
    pick = r.random()
    if pick < 0.08:
        return r.choice([(1, 1), (5, 3), (3, 5), (1, 40), (40, 1), (2, 2)])
    if pick < 0.12:
        return (17, 400)
    if pick < 0.2 or big:
        # Wide enough for the guided filter to work on a subsample.
        return (r.randint(320, 700), r.randint(2, 60))
    return (r.randint(2, 120), r.randint(2, 90))


def stage_line(r, kind, img=None):
    w, h = size(r, big=kind == "prep" and r.random() < 0.08)
    line = [f"kind={kind}", f"w={w}", f"h={h}", f"seed={r.randint(1, 99999)}"]
    if kind == "prep":
        line += [f"img={img or r.choice(['scene', 'scene', 'enc'])}", f"in={r.choice(SPACES)}"] + prep_keys(r)
    elif kind == "prepare":
        line += [f"img={img or r.choice(['scene', 'enc'])}", f"in={r.choice(SPACES)}", f"cctf_in={r.randint(0, 1)}",
                 f"ae={r.choice([0, round(r.uniform(-4, 4), 6)])}", f"ev={r.choice([0, round(r.uniform(-4, 4), 3)])}"]
        if r.random() < 0.4:
            line.append(f"wb={matrix(r)}")
        if r.random() < 0.6:
            line += prep_keys(r)
    elif kind == "post":
        line += [f"img={img or r.choice(['enc', 'enc', 'scene'])}", f"out={r.choice(SPACES)}",
                 f"cctf_out={r.randint(0, 1)}"] + post_keys(r)
    elif kind == "resize":
        line.append(f"img={img or 'scene'}")
        if r.random() < 0.5:
            line.append(f"uf={r.choice([1, 0.5, 2, 1.5, round(r.uniform(0.02, 3.5), r.choice([2, 6]))])}")
        else:
            line.append(f"long={r.randint(16, 420)}")
    elif kind == "wb":
        line += [f"img={img or r.choice(['scene', 'enc', 'black', 'negative'])}", f"wb={matrix(r)}"]
    elif kind in ("clip", "quant8", "quant16"):
        line += [f"img={img or r.choice(['enc', 'scene', 'nan', 'inf', 'denorm', 'black'])}", f"cctf_out={r.randint(0, 1)}"]
    elif kind == "gain":
        u = lambda a, b: round(r.uniform(a, b), 4)
        line.append("gain_blurs=" + ",".join(str(r.choice([0, u(0, 2), u(0, 9)])) for _ in range(r.randint(1, 3))))
        usm = [f"{u(0.1, 4)},{u(0.05, 2)}" for _ in range(r.randint(0, 2))]
        if usm:
            line.append("gain_usm=" + ",".join(usm))
        if r.random() < 0.5:
            line.append(f"gain_bands={u(0.05, 4)},{u(0.05, 8)},{u(0.1, 1.2)},{u(0, 0.8)},{u(0, 0.8)}")
        line.append(f"ps={r.choice([0.5, 0.25, u(0.04, 1.1)])}")
    return line


KINDS = ["prep"] * 8 + ["prepare"] * 3 + ["post"] * 3 + ["resize"] * 3 + ["wb", "clip", "quant8", "quant16", "gain"]


def stages(count, seed):
    r = random.Random(seed)
    return [f"c{i} " + " ".join(stage_line(r, r.choice(KINDS))) for i in range(count)]


def edges():
    """Tiny frames, non-finite and extreme pixels, values Rust refuses."""
    r = random.Random(7)
    out = []
    add = lambda line: out.append(f"e{len(out)} " + line)
    images = ["nan", "inf", "huge", "denorm", "black", "negative", "enc"]
    some = ["xev=1.5", "hl=-90", "hl=60", "sh=40 co=25 li=-10 ga=15 cb=30 sa=-12 md=45",
            "xev=-0.5 hl=-120 sh=-60 co=-40 cb=-80", "li=100 ga=100", "li=-100 ga=-100", ""]
    for img in images:
        for keys in some:
            add(f"kind=prep img={img} w=90 h=70 seed=3 {keys}".strip())
            add(f"kind=prepare img={img} w=90 h=70 seed=4 ae=0.7 cctf_in=1 in=sRGB {keys}".strip())
        for kind in ["post", "resize", "wb", "clip", "quant8", "quant16"]:
            extra = {"post": "pbr=30 pco=40 psa=60 cctf_out=1", "resize": "uf=1.7",
                     "wb": "wb=1.2,-0.1,-0.1,-0.05,1.1,-0.05,0,-0.2,1.2"}.get(kind, "cctf_out=0")
            add(f"kind={kind} img={img} w=90 h=70 seed=5 {extra}")
    for w, h in [(1, 1), (5, 3), (3, 5), (17, 400), (400, 17), (1, 300), (300, 1), (2, 2), (640, 2), (2, 640)]:
        for keys in some[:5]:
            if keys:
                add(f"kind=prep w={w} h={h} seed=9 {keys}")
        add(f"kind=post img=enc w={w} h={h} pbr=-30 pwh=20 psa=-40")
        for keys in ["uf=0.01", "uf=3", "long=16", "long=333", "uf=1", "uf=1.0000001"]:
            add(f"kind=resize w={w} h={h} seed=2 {keys}")
    for bad in ["xev=3.01", "xev=nan", "hl=-181", "hl=101", "sh=100.5", "co=nan", "li=inf", "ga=-101", "cb=1e9",
                "sa=-inf", "md=101"]:
        add(f"kind=prep w=12 h=9 {bad}")
    for bad in ["uf=0", "uf=-1", "uf=nan", "uf=inf", "long=15", "long=65536", "long=100 uf=2", "uf=400"]:
        add(f"kind=resize w=40 h=30 {bad}")
    add("kind=resize w=100 h=100 uf=200")
    add("kind=resize w=100 h=1 long=65535")
    for ps in [1, 0.999999, 0.5, 0.01]:
        add(f"kind=gain ps={ps} gain_blurs=0,0.65,0 gain_usm=0.7,0.7")
        add(f"kind=gain ps={ps} gain_blurs=3,12.5 gain_bands=1.3,2.1,0.8,0.4,0.3")
    return out


def renders(count, seed, base=None):
    """The calibration sweep's random settings, each with something of ours on."""
    r = random.Random(seed)
    base = base or sweep.options(count, seed)
    out = []
    for i, line in enumerate(base):
        # Few of the other settings on half the lines, so ours carry the image.
        parts = line.split(" ")
        if r.random() < 0.4:
            parts = parts[:4] + r.sample(parts[4:], min(len(parts) - 4, r.randint(0, 3)))
        big = r.random()
        if big < 0.08:
            parts = [p for p in parts if not p.startswith(("w=", "h="))]
            parts += [f"w={r.randint(320, 700)}", f"h={r.randint(2, 40)}"]
        elif big < 0.14:
            parts = [p for p in parts if not p.startswith(("w=", "h="))]
            w, h = r.choice([(1, 1), (5, 3), (17, 400), (1, 30), (30, 1)])
            parts += [f"w={w}", f"h={h}"]
        on = set(r.sample(["prep", "post", "size", "ps", "wb"], r.choice([1, 1, 2, 3, 5])))
        ours = [f"seed={r.randint(1, 99999)}"]
        if r.random() < 0.3:
            ours.append(f"img={r.choice(['enc', 'negative', 'black', 'huge'])}" if r.random() < 0.3 else "img=enc")
        if "prep" in on:
            ours += prep_keys(r)
        if "post" in on:
            ours += post_keys(r)
        if "size" in on:
            if r.random() < 0.6:
                ours.append(f"uf={r.choice([0.5, 1.5, 2, round(r.uniform(0.1, 2.5), r.choice([2, 6]))])}")
            else:
                ours.append(f"long={r.randint(16, 260)}")
        if "ps" in on:
            ours.append(f"ps={r.choice([0.5, 0.25, round(r.uniform(0.03, 0.99), 4)])}")
        if "wb" in on:
            ours.append(f"wb={matrix(r)}")
        out.append(f"r{seed}_{i} " + " ".join(parts + ours))
    return out


def run_renders(lines, label):
    total = [0, 0, 0, 0, 0.0, 0]
    refused = []
    over = []
    for start in range(0, len(lines), BATCH):
        batch = lines[start:start + BATCH]
        os.makedirs(TMP, exist_ok=True)
        with open(f"{TMP}/list", "w") as f:
            f.write("\n".join(batch) + "\n")
        a = subprocess.run([RUST, "renders", f"{TMP}/list", "data", TMP], capture_output=True, text=True)
        if a.returncode:
            sys.exit(f"Rust failed: {a.stderr[-2000:]}")
        todo = []
        for line in batch:
            name = line.split()[0]
            status = open(f"{TMP}/{name}.txt").read()
            if status == "panic":
                refused.append(line)
            else:
                todo.append(line)
        while todo:
            with open(f"{TMP}/list", "w") as f:
                f.write("\n".join(todo) + "\n")
            b = subprocess.run([BLOOD, "sweep-prep", f"{TMP}/list", "data", TMP], capture_output=True, text=True)
            done = []
            for entry in b.stdout.splitlines():
                if entry.startswith("AT "):
                    done.append(entry[3:])
                    continue
                m = re.match(r"(\S+): (\d+)/(\d+) differ, max abs (\S+), max ulp (\d+)", entry)
                if m:
                    total[1] += 1
                    total[3] += int(m[2])
                    total[4] = max(total[4], float(m[4]))
                    total[5] = max(total[5], int(m[5]))
                    if not (float(m[4]) <= 1e-6 or int(m[5]) <= 4):
                        over.append(entry + " | " + next(l for l in todo if l.split()[0] == m[1]))
                elif entry.startswith("TOTAL"):
                    m = re.match(r"TOTAL renders: (\d+) cases, (\d+) mismatched, (\d+) values", entry)
                    total[2] += int(m[3])
                else:
                    name = entry.split(":")[0]
                    total[1] += 1
                    over.append(entry + " | " + next((l for l in todo if l.split()[0] == name), ""))
            if b.returncode == 0:
                total[0] += len(todo)
                break
            bad = done[-1] if done else todo[0].split()[0]
            line = next(l for l in todo if l.split()[0] == bad)
            over.append(f"Blood trapped: {b.stderr.strip()[-300:]} | {line}")
            total[0] += len(done)
            todo = todo[len(done):]
        shutil.rmtree(TMP)
    print(f"{label}: {total[0]} cases compared, {total[1]} not bit-identical, values differing {total[3]}, "
          f"max abs {total[4]}, max ulp {total[5]}, {len(over)} over tolerance or failed, {len(refused)} Rust panics")
    if over:
        os.makedirs("/tmp/bloodprep", exist_ok=True)
        with open("/tmp/bloodprep/over.txt", "w") as f:
            f.write("\n".join(over) + "\n")
    for entry in over[:12]:
        print(entry[:200])
    for line in refused[:4]:
        print("Rust panics:", line[:300])
    return refused


def run_tones(count, seed):
    """The tone graph: the calibration sweep's settings through both."""
    r = random.Random(seed)
    lines = []
    for i, line in enumerate(sweep.options(count, seed)):
        parts = [p for p in line.split(" ") if not p.startswith(("w=", "h=", "in=", "out="))]
        parts += [f"count={r.choice([1, 2, 3, 17, 64, 257])}", f"bins={r.choice([1, 2, 16, 64, 100])}",
                  f"hev={round(r.uniform(-12, 12), 3)}", f"seed={r.randint(1, 9999)}"]
        lines.append(f"t{seed}_{i} " + " ".join(parts))
    same = values = 0
    for start in range(0, len(lines), 40):
        os.makedirs(TMP, exist_ok=True)
        batch = lines[start:start + 40]
        with open(f"{TMP}/list", "w") as f:
            f.write("\n".join(batch) + "\n")
        a = subprocess.run([RUST, "tone", f"{TMP}/list", "data", TMP], capture_output=True, text=True)
        b = subprocess.run([BLOOD, "tone-prep", f"{TMP}/list", "data", TMP], capture_output=True, text=True)
        if a.returncode or b.returncode:
            print(f"batch {start}: Rust {a.returncode} Blood {b.returncode} {a.stderr[-400:]} {b.stderr[-400:]}")
        for line in batch:
            name = line.split()[0]
            try:
                x, y = (open(f"{TMP}/{name}.{side}.txt").read().split() for side in ("rust", "blood"))
            except OSError:
                print("missing", line[:300])
                continue
            differ = sum(p != q for p, q in zip(x, y)) + abs(len(x) - len(y))
            values += len(x)
            if differ:
                print(f"{differ} differ | {line[:300]}")
            else:
                same += 1
        shutil.rmtree(TMP)
    print(f"tone seed {seed}: {same}/{len(lines)} cases bit-identical, {values} values")


def run_stages(lines, label):
    totals = {}
    for start in range(0, len(lines), 150):
        os.makedirs(TMP, exist_ok=True)
        with open(f"{TMP}/list", "w") as f:
            f.write("\n".join(lines[start:start + 150]) + "\n")
        a = subprocess.run([RUST, "stages", f"{TMP}/list", TMP], capture_output=True, text=True)
        if a.returncode:
            sys.exit(f"Rust failed: {a.stderr[-2000:]}")
        b = subprocess.run([BLOOD, "check-prep", f"{TMP}/list", TMP], capture_output=True, text=True)
        for entry in b.stdout.splitlines():
            m = re.match(r"TOTAL (\S+): (\d+) cases, (\d+) mismatched, (\d+) values, (\d+) differ, max abs (\S+), max ulp (\d+)", entry)
            if m:
                t = totals.setdefault(m[1], [0, 0, 0, 0, 0.0, 0])
                for i in range(4):
                    t[i] += int(m[i + 2])
                t[4], t[5] = max(t[4], float(m[6])), max(t[5], int(m[7]))
            else:
                name = entry.split()[0]
                setting = next((l for l in lines if l.split()[0] == name), "")
                print(entry, "|", setting)
        if b.returncode:
            print(f"Blood exited {b.returncode} in batch at {start}: {b.stderr[-1500:]}")
        shutil.rmtree(TMP)
    print(f"{label}:")
    for k, t in totals.items():
        print(f"  {k}: {t[0]} cases, {t[1]} mismatched, {t[2]} values, {t[3]} differ, max abs {t[4]}, max ulp {t[5]}")


if __name__ == "__main__":
    mode = sys.argv[1]
    if mode in ("lab", "convert"):
        # The lab scanner or the convert route with ours around it. One Rust
        # process per case: its lab table cache mixes up some settings.
        import sweep_lab
        BATCH = 1
        n, at = int(sys.argv[2]), int(sys.argv[3])
        cases = sweep_lab.lab_cases(n, at) if mode == "lab" else sweep_lab.convert_cases(n, at)
        cases = [" ".join(t for t in c.split() if not t.startswith("spike=")) for c in cases]
        run_renders(renders(n, at, cases), f"{mode} seed {at}")
        sys.exit()
    count = int(sys.argv[2]) if len(sys.argv) > 2 else 600
    seed = int(sys.argv[3]) if len(sys.argv) > 3 else 1
    if mode == "stages":
        run_stages(stages(count, seed), f"stages seed {seed}")
    elif mode == "edges":
        run_stages(edges(), "edges")
    elif mode == "tone":
        run_tones(count, seed)
    elif mode == "renders":
        run_renders(renders(count, seed), f"renders seed {seed}")
