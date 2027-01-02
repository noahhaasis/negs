"""Random renders by the old and the new Rust engine: old_new.py <old bin> <new bin> <count> <seed> [shards]"""
import sys, os, subprocess, tempfile, shutil, collections
import numpy as np
from concurrent.futures import ThreadPoolExecutor
sys.path.insert(0, os.path.dirname(__file__))
import sweep
old, new, count, seed = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
shards = int(sys.argv[5]) if len(sys.argv) > 5 else 4
lines = sweep.options(count, seed)
lines = [f"c{i} {l}" for i, l in enumerate(lines)]
root = tempfile.mkdtemp()
def ulp(a, b):
    a, b = (x.view(np.int32).astype(np.int64) for x in (a, b))
    f = lambda v: np.where(v < 0, -(v & 0x7fffffff), v)
    return np.abs(f(a) - f(b))
def shard(i):
    res = []
    d = f"{root}/{i}"; os.makedirs(d)
    mine = lines[i::shards]
    for k in range(0, len(mine), 25):
        part = mine[k:k + 25]
        open(f"{d}/list", "w").write("\n".join(part) + "\n")
        for name, b in (("o", old), ("n", new)):
            subprocess.run([b, f"{d}/list", "data", f"{d}/{name}"], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for line in part:
            c = line.split()[0]
            there = [os.path.exists(f"{d}/{x}/{c}/out.f32") for x in "on"]
            if not all(there):
                res.append((c, "rejected by both" if not any(there) else "REJECTED BY ONE", 0, 0, 0, 0, 0)); continue
            for f in sorted(os.listdir(f"{d}/o/{c}")):
                t = np.float32 if f.endswith(".f32") else np.float64 if f.endswith(".f64") else None
                if t is None: continue
                a, b = (np.fromfile(f"{d}/{x}/{c}/{f}", t) for x in "on")
                if a.shape != b.shape: res.append((c, f, "SHAPE", line)); continue
                same = a.tobytes() == b.tobytes()
                if same: res.append((c, f, 0, 0, 0, 0, a.size)); continue
                if t is np.float32:
                    neq = a.view(np.int32) != b.view(np.int32)
                    both = np.isnan(a) & np.isnan(b); neq &= ~both
                    m = np.nanmax(np.abs(a.astype(float) - b)); u = int(ulp(a, b)[neq].max()) if neq.any() else 0
                else:
                    neq = a != b; m = np.nanmax(np.abs(a - b)); u = -1
                q = lambda v: np.floor(np.clip(np.nan_to_num(v.astype(np.float64)), 0, 1) * 65535 + .5)
                res.append((c, f, int(neq.sum()), float(m), u, int((q(a) != q(b)).sum()), a.size))
        shutil.rmtree(f"{d}/o"); shutil.rmtree(f"{d}/n")
    return res
with ThreadPoolExecutor(shards) as ex: res = [r for s in ex.map(shard, range(shards)) for r in s]
shutil.rmtree(root)
by = collections.defaultdict(list)
for r in res: by[r[1]].append(r)
print(f"{len(lines)} renders", {k: len(v) for k, v in by.items() if "REJ" in k.upper()})
for f, rs in sorted(by.items()):
    bad = [r for r in rs if r[2]]
    if any(r[2] == "SHAPE" for r in rs): print(f, "SHAPE MISMATCH"); continue
    if not bad and f != "out.f32": continue
    print(f"{f}: {len(rs)-len(bad)}/{len(rs)} identical, {sum(r[2] for r in rs)} of {sum(r[6] for r in rs)} values differ, max abs {max(r[3] for r in rs):.3g}, max ulp {max(r[4] for r in rs)}, 16-bit values differing {sum(r[5] for r in rs)}")
    for r in sorted(bad, key=lambda r: -r[3])[:3]: print("   ", r[0], r[2:], next(l for l in lines if l.split()[0] == r[0])[:300])
