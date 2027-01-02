import ctypes
import math
import numpy as np
from scipy import ndimage, stats

LIB = ctypes.CDLL("/Users/noahhaasis/Projects/negs/.claude/worktrees/blood-port/rust-wip/grain-review/wgsl_sim.so")
LIB.sim_today_f32.argtypes = [ctypes.c_float, ctypes.c_float, ctypes.c_float, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_uint32, ctypes.POINTER(ctypes.c_double)]
LIB.sim_thin_f32.argtypes = [ctypes.c_float, ctypes.c_float, ctypes.c_float, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_uint32, ctypes.POINTER(ctypes.c_double)]

def splitmix32(x):
    z = np.uint32(x)
    z = np.uint32((z ^ (z >> np.uint32(16))) * np.uint32(0x85ebca6b))
    z = np.uint32((z ^ (z >> np.uint32(13))) * np.uint32(0xc2b2ae35))
    return np.uint32(z ^ (z >> np.uint32(16)))

def hash_uniform_vec(gidx, key):
    k = splitmix32(np.uint32(key))
    h = splitmix32(gidx ^ k)
    raw = ((h >> np.uint32(8)).astype(np.float32) + np.float32(0.5)) * np.float32(1.0 / 16777216.0)
    return np.minimum(raw, np.float32(0.99999994)).astype(np.float64)

def poisson_icdf_vec(u, lam):
    return stats.poisson.ppf(np.clip(u, 1e-7, 0.99999994), lam)

print("=== CLAIM 4: INDEPENDENT MOD INTERACTION TEST FOR THIN vs TODAY ===")
SIZE = 512
N = SIZE * SIZE
gidx = np.arange(N, dtype=np.uint32)
# Representative Portra 400 midtone single-layer params: d_in=0.6, dmax=1.6, npp=150, gu=0.97
d_in, dmax, npp, gu = 0.6, 1.6, 150.0, 0.97
p = max(1e-6, min(1.0 - 1e-6, d_in / dmax))
sat = 1.0 - p * gu * (1.0 - 1e-6)
od = dmax / npp
lam_thin = npp * p / sat

def draw_3ch(method, base_seed, luma_grain=0.0):
    mask = hash_uniform_vec(gidx, base_seed + 500) < luma_grain if luma_grain > 0 else np.zeros(N, dtype=bool)
    u_sh = hash_uniform_vec(gidx, base_seed + 300) if luma_grain > 0 else None
    k_sh = poisson_icdf_vec(u_sh, lam_thin) if luma_grain > 0 else None
    out = np.empty((3, SIZE, SIZE), dtype=np.float64)
    buf = np.empty(N, dtype=np.float64)
    ptr = buf.ctypes.data_as(ctypes.POINTER(ctypes.c_double))
    for ch in range(3):
        if method == "today":
            LIB.sim_today_f32(ctypes.c_float(npp), ctypes.c_float(p), ctypes.c_float(gu), ch + base_seed, 0, N, ptr)
        else:
            LIB.sim_thin_f32(ctypes.c_float(npp), ctypes.c_float(p), ctypes.c_float(gu), ch + base_seed, 0, N, ptr)
        dev = np.where(mask, k_sh, buf) if luma_grain > 0 else buf.copy()
        out[ch] = (dev * od * sat).reshape(SIZE, SIZE)
    return out

# 1. Luma 1.0: bit-identical!
t_l1 = draw_3ch("today", 0, luma_grain=1.0)
n_l1 = draw_3ch("thin", 0, luma_grain=1.0)
print(f"1. Luma 100%: max |today - thin| = {np.max(np.abs(t_l1 - n_l1)):.3e} (exact bit-identity expected)")

# 2. Luma 0.4: exact identity on coupled pixels, matching RG correlation and std
t_l4 = draw_3ch("today", 0, luma_grain=0.4)
n_l4 = draw_3ch("thin", 0, luma_grain=0.4)
t_l4_s1 = draw_3ch("today", 1000, luma_grain=0.4)
coupled_frac = np.mean(hash_uniform_vec(gidx, 500) < 0.4)
exact_match_frac = np.mean(t_l4[0].ravel() == n_l4[0].ravel())
rg_t = np.corrcoef(t_l4[0].ravel(), t_l4[1].ravel())[0, 1]
rg_s1 = np.corrcoef(t_l4_s1[0].ravel(), t_l4_s1[1].ravel())[0, 1]
rg_n = np.corrcoef(n_l4[0].ravel(), n_l4[1].ravel())[0, 1]
print(f"2. Luma 40%: coupled_frac={coupled_frac*100:.2f}%, exact pixel match={exact_match_frac*100:.2f}% | corr_RG: today={rg_t:.4f}, today_s1={rg_s1:.4f}, thin={rg_n:.4f}")

# 3. Sparkle 0.3 + Clumping 0.5 + Amount 1.5 + Micro-structure (sigma=0.2)
def apply_mods(img, base_seed, sparkle=0.3, amount=1.5, clump=True, micro_sigma=0.2):
    out = np.empty_like(img)
    sp_lam = 0.003 * 36.0 # 6um pixel
    sp_u = hash_uniform_vec(gidx, base_seed + 700)
    sp_x = ((poisson_icdf_vec(sp_u, sp_lam) - sp_lam) / math.sqrt(sp_lam)).reshape(SIZE, SIZE)
    var = p * dmax * od * sat
    keep = math.sqrt(1.0 - sparkle)
    for ch in range(3):
        delta = img[ch] - d_in
        delta = keep * delta + math.sqrt(sparkle * var) * sp_x
        delta *= amount
        if clump:
            m_band = ndimage.gaussian_filter(delta, sigma=1.78, mode="reflect")
            c_band = ndimage.gaussian_filter(m_band, sigma=3.08, mode="reflect")
            g = d_in + 0.6 * delta + 0.4 * m_band + 0.4 * c_band
        else:
            g = d_in + delta
        # micro-structure
        sig2 = math.log1p(micro_sigma * micro_sigma)
        u1 = hash_uniform_vec(gidx, base_seed + 1000 + ch * 2)
        u2 = hash_uniform_vec(gidx, base_seed + 1000 + ch * 2 + 1)
        z = np.sqrt(-2.0 * np.log(u1)) * np.cos(2.0 * math.pi * u2)
        mc = np.exp(z * math.sqrt(sig2) - 0.5 * sig2).reshape(SIZE, SIZE)
        out[ch] = ndimage.gaussian_filter(g * mc, sigma=0.89, mode="reflect")
    return out

m_t0 = apply_mods(draw_3ch("today", 0), 0)
m_t1 = apply_mods(draw_3ch("today", 1000), 1000)
m_th = apply_mods(draw_3ch("thin", 0), 0)
for label, arr in [("today-s0", m_t0), ("today-s1", m_t1), ("thin-s0 ", m_th)]:
    p0 = arr[0]
    d = p0 - p0.mean()
    ac1 = np.mean(d[:, :-1] * d[:, 1:]) / d.var()
    rg = np.corrcoef(arr[0].ravel(), arr[1].ravel())[0, 1]
    print(f"3. Combined mods ({label}): mean={p0.mean():.5f} std={p0.std():.5f} skew={stats.skew(d.ravel()):+.4f} kurt={stats.kurtosis(d.ravel()):+.4f} ac10={ac1:.4f} corr_RG={rg:.4f}")
