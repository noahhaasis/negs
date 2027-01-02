import ctypes
import math
import numpy as np

LIB = ctypes.CDLL("/Users/noahhaasis/Projects/negs/.claude/worktrees/blood-port/rust-wip/grain-review/wgsl_sim.so")
LIB.sim_today_f32.argtypes = [ctypes.c_float, ctypes.c_float, ctypes.c_float, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_uint32, ctypes.POINTER(ctypes.c_double)]
LIB.sim_thin_f32.argtypes = [ctypes.c_float, ctypes.c_float, ctypes.c_float, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_uint32, ctypes.POINTER(ctypes.c_double)]

def corr(a, b):
    a = a - a.mean()
    b = b - b.mean()
    d = math.sqrt(np.dot(a, a) * np.dot(b, b))
    return float(np.dot(a, b) / d) if d > 0 else 0.0

print("=== CLAIM 5: EDITING STABILITY / SLIDER SHIMMER ANALYSIS ===")
N = 200_000
a1 = np.empty(N, dtype=np.float64)
a2 = np.empty(N, dtype=np.float64)
b1 = np.empty(N, dtype=np.float64)
b2 = np.empty(N, dtype=np.float64)
pa1 = a1.ctypes.data_as(ctypes.POINTER(ctypes.c_double))
pa2 = a2.ctypes.data_as(ctypes.POINTER(ctypes.c_double))
pb1 = b1.ctypes.data_as(ctypes.POINTER(ctypes.c_double))
pb2 = b2.ctypes.data_as(ctypes.POINTER(ctypes.c_double))

# 1. Measure correlation across the lam=10 cliff for Thin vs p=0.5 and np=30 cliffs for Today!
print("\n1. Branch discontinuity check (single-layer raw draws, N=200k):")
# Thin across lam=10: npp=20, gu=0.6 -> sat=1-0.6p; lam_thin=10 at 20*p/(1-0.6p)=10 => 20p=10-6p => p=10/26=0.3846
for label, npp, gu, p1, p2 in [
    ("Thin lam=10 cliff (Tri-X L0@12um)", 19.23, 0.60, 0.391, 0.396),
    ("Thin away from cliff (lam~5)", 19.23, 0.60, 0.220, 0.225),
    ("Thin away from cliff (lam~20)", 19.23, 0.60, 0.600, 0.605),
    ("Today p=0.5 cliff (Tri-X L0@12um)", 19.23, 0.60, 0.497, 0.503),
    ("Today np=30 cliff (Tri-X L1@12um)", 48.09, 0.60, 0.415, 0.425),
    ("Today lam_today=10 cliff (Tri-X L0@6um)", 4.81, 0.60, 0.855, 0.870),
    ("Portra400 L0@6um lam_thin=10 cliff", 65.0, 0.97, 0.132, 0.136),
    ("Portra400 L0@6um p=0.5 cliff", 65.0, 0.97, 0.497, 0.503),
    ("Portra400 L0@6um np=30 cliff", 65.0, 0.97, 0.310, 0.320),
]:
    LIB.sim_today_f32(ctypes.c_float(npp), ctypes.c_float(p1), ctypes.c_float(gu), 0, 0, N, pa1)
    LIB.sim_today_f32(ctypes.c_float(npp), ctypes.c_float(p2), ctypes.c_float(gu), 0, 0, N, pa2)
    LIB.sim_thin_f32(ctypes.c_float(npp), ctypes.c_float(p1), ctypes.c_float(gu), 0, 0, N, pb1)
    LIB.sim_thin_f32(ctypes.c_float(npp), ctypes.c_float(p2), ctypes.c_float(gu), 0, 0, N, pb2)
    sat1 = 1.0 - p1 * gu * (1.0 - 1e-6)
    sat2 = 1.0 - p2 * gu * (1.0 - 1e-6)
    print(f"  {label:40s} | lam_th:{npp*p1/sat1:5.2f}->{npp*p2/sat2:5.2f} | Today corr={corr(a1,a2):+.4f} | Thin corr={corr(b1,b2):+.4f}")

# 2. Sweep p across [0.02, 0.98] in steps of dp = 0.005 (~0.01-0.02 EV) and dp = 0.03 (~0.1 EV)
# Compare fraction of tonal range with high shimmer (corr < 0.7) and mean correlation!
print("\n2. Full tonal-range shimmer sweep across p in [0.02, 0.98] (raw draw correlation for step dp):")
for stock, npp, gu in [
    ("Tri-X L0 @ 6um (24MP)", 4.81, 0.60),
    ("Tri-X L1 @ 6um (24MP)", 12.02, 0.60),
    ("Tri-X L0 @ 12um (agree.txt)", 19.23, 0.60),
    ("Tri-X L1 @ 12um (agree.txt)", 48.09, 0.60),
    ("Portra400 L0 @ 6um (24MP)", 65.0, 0.97),
    ("Portra400 L2 @ 6um (24MP)", 260.0, 0.97),
    ("Portra400 L0 @ 18um (drag)", 585.0, 0.97),
]:
    for dp in [0.005, 0.03]:
        ps = np.arange(0.02, 0.98 - dp, 0.01)
        ct, cn = [], []
        N_s = 30_000
        for p in ps:
            LIB.sim_today_f32(ctypes.c_float(npp), ctypes.c_float(p), ctypes.c_float(gu), 0, 0, N_s, pa1)
            LIB.sim_today_f32(ctypes.c_float(npp), ctypes.c_float(p+dp), ctypes.c_float(gu), 0, 0, N_s, pa2)
            LIB.sim_thin_f32(ctypes.c_float(npp), ctypes.c_float(p), ctypes.c_float(gu), 0, 0, N_s, pb1)
            LIB.sim_thin_f32(ctypes.c_float(npp), ctypes.c_float(p+dp), ctypes.c_float(gu), 0, 0, N_s, pb2)
            ct.append(corr(a1[:N_s], a2[:N_s]))
            cn.append(corr(b1[:N_s], b2[:N_s]))
        ct, cn = np.array(ct), np.array(cn)
        print(f"  {stock:28s} dp={dp:.3f} | Today: mean={ct.mean():.3f} min={ct.min():+.3f} (at p={ps[np.argmin(ct)]:.2f}) <0.7:{np.sum(ct<0.7):2d}/{len(ps)} | Thin: mean={cn.mean():.3f} min={cn.min():+.3f} (at p={ps[np.argmin(cn)]:.2f}) <0.7:{np.sum(cn<0.7):2d}/{len(ps)}")
