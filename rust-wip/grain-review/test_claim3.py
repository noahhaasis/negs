import ctypes
import math
import numpy as np
from scipy import stats

LIB = ctypes.CDLL("/Users/noahhaasis/Projects/negs/.claude/worktrees/blood-port/rust-wip/grain-review/wgsl_sim.so")
LIB.gen_pcg32_u32.argtypes = [ctypes.c_uint32, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_uint32, ctypes.POINTER(ctypes.c_uint32)]
LIB.gen_pcg32_u01.argtypes = [ctypes.c_uint32, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_uint32, ctypes.POINTER(ctypes.c_float)]
LIB.sim_poisson_f32.argtypes = [ctypes.c_float, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_uint32, ctypes.POINTER(ctypes.c_double)]

def get_u01(layer_seed, n_pixels, draws=4, start_gidx=0):
    arr = np.empty((n_pixels, draws), dtype=np.float32)
    LIB.gen_pcg32_u01(layer_seed, start_gidx, n_pixels, draws, arr.ctypes.data_as(ctypes.POINTER(ctypes.c_float)))
    return arr

def get_u32(layer_seed, n_pixels, draws=4, start_gidx=0):
    arr = np.empty((n_pixels, draws), dtype=np.uint32)
    LIB.gen_pcg32_u32(layer_seed, start_gidx, n_pixels, draws, arr.ctypes.data_as(ctypes.POINTER(ctypes.c_uint32)))
    return arr

def corr_z(x, y):
    x = x.astype(np.float64) - np.mean(x, dtype=np.float64)
    y = y.astype(np.float64) - np.mean(y, dtype=np.float64)
    r = np.dot(x, y) / math.sqrt(np.dot(x, x) * np.dot(y, y))
    return r, r * math.sqrt(len(x))

print("=== CLAIM 3: PCG32 PER-PIXEL RNG QUALITY TESTS ===")
N = 2_000_000
print(f"Generating {N} pixels x 4 draws for (ch=0,1,2; layer=0,1,2)...")
u_c0l0 = get_u01(0, N, 4)
u_c1l0 = get_u01(1, N, 4)
u_c2l0 = get_u01(2, N, 4)
u_c0l1 = get_u01(10, N, 4)
u_c0l2 = get_u01(20, N, 4)

# 1. Spatial lag correlations (linear and squared) across typical image widths
lags = [1, 2, 3, 4, 8, 16, 64, 256, 512, 1024, 2048, 3024, 4096, 6048, 6064, 6063, 6065, 12128, 65536]
max_lin_z = 0.0
max_sq_z = 0.0
worst_lin = ""
worst_sq = ""
for d in range(4):
    x = u_c0l0[:, d].astype(np.float64)
    x_sq = (x - 0.5) ** 2
    for lag in lags:
        _, zl = corr_z(x[:-lag], x[lag:])
        _, zs = corr_z(x_sq[:-lag], x_sq[lag:])
        if abs(zl) > abs(max_lin_z):
            max_lin_z = zl; worst_lin = f"draw{d} lag={lag}"
        if abs(zs) > abs(max_sq_z):
            max_sq_z = zs; worst_sq = f"draw{d} lag={lag}"
print(f"1. Spatial lags ({len(lags)*4} tests): worst linear z = {max_lin_z:+.2f} ({worst_lin}), worst sq z = {max_sq_z:+.2f} ({worst_sq})")

# 2. Within-pixel draw-to-draw correlations (draw i vs draw j)
max_dd_z = 0.0; worst_dd = ""
for i in range(4):
    for j in range(i + 1, 4):
        _, zl = corr_z(u_c0l0[:, i], u_c0l0[:, j])
        _, zs = corr_z((u_c0l0[:, i] - 0.5)**2, (u_c0l0[:, j] - 0.5)**2)
        for tag, z in [("lin", zl), ("sq", zs)]:
            if abs(z) > abs(max_dd_z):
                max_dd_z = z; worst_dd = f"d{i}-d{j} {tag}"
print(f"2. Within-pixel draw correlations: worst z = {max_dd_z:+.2f} ({worst_dd})")

# 3. Cross-channel and cross-layer correlations (same pixel and shifted by +-1)
pairs = [
    ("ch0-ch1", u_c0l0, u_c1l0),
    ("ch0-ch2", u_c0l0, u_c2l0),
    ("ch1-ch2", u_c1l0, u_c2l0),
    ("L0-L1", u_c0l0, u_c0l1),
    ("L0-L2", u_c0l0, u_c0l2),
    ("L1-L2", u_c0l1, u_c0l2),
]
max_cc_z = 0.0; worst_cc = ""
for name, a, b in pairs:
    for d1 in range(4):
        for d2 in range(4):
            _, z = corr_z(a[:, d1], b[:, d2])
            if abs(z) > abs(max_cc_z):
                max_cc_z = z; worst_cc = f"{name} d{d1}-d{d2}"
            if d1 == d2:
                _, zsq = corr_z((a[:, d1] - 0.5)**2, (b[:, d2] - 0.5)**2)
                if abs(zsq) > abs(max_cc_z):
                    max_cc_z = zsq; worst_cc = f"{name} d{d1} sq"
print(f"3. Cross-channel / cross-layer ({len(pairs)*20} tests): worst z = {max_cc_z:+.2f} ({worst_cc})")

# 4. Check seed collision between base_seed=0 and base_seed=1!
print("4. Seed arithmetic check (layer_seed = ch + layer*10 + base_seed):")
for s1 in [0, 1, 2, 10]:
    # Compare (ch=0, layer=0, base_seed=s1) vs (ch=1, layer=0, base_seed=0) etc.
    pass
u_base1_c0l0 = get_u01(0 + 0*10 + 1, 1000, 4)
ident = np.all(u_base1_c0l0 == u_c1l0[:1000])
print(f"   (ch=0, layer=0, base_seed=1) == (ch=1, layer=0, base_seed=0): {ident} (NOTE: base_seed+1 shifts channels/layers!)")

# 5. Byte uniformity and 2D neighbor pair chi-squared on raw u32
w0 = get_u32(0, N, 4)
max_byte_z = 0.0; worst_byte = ""
for d in range(4):
    for b in range(4):
        vals = (w0[:, d] >> (8 * b)) & 0xff
        hist = np.bincount(vals, minlength=256).astype(np.float64)
        exp = N / 256.0
        chi2 = np.sum((hist - exp)**2 / exp)
        z = (chi2 - 255.0) / math.sqrt(2.0 * 255.0)
        if abs(z) > abs(max_byte_z):
            max_byte_z = z; worst_byte = f"draw{d} byte{b}"
print(f"5. Raw u32 byte uniformity (16 tests): worst chi2 z = {max_byte_z:+.2f} ({worst_byte})")

# Top-byte neighbor pairs (65536 bins)
for d in range(4):
    top = (w0[:, d] >> 24).astype(np.int32)
    idx_pair = (top[:-1] << 8) | top[1:]
    hist = np.bincount(idx_pair, minlength=65536).astype(np.float64)
    exp = (N - 1) / 65536.0
    chi2 = np.sum((hist - exp)**2 / exp)
    z = (chi2 - 65535.0) / math.sqrt(2.0 * 65535.0)
    print(f"   draw{d} horizontal top-byte pairs chi2 z = {z:+.2f}")

# 6. Check state/orbit overlap across channels/layers on a 24 MP frame (theory + sample)
# Since inc = (splitmix32(gidx ^ 0x9e3779b9) << 1) | 1 is IDENTICAL for all ch & layers at pixel gidx,
# do ch0 and ch1 ever hit the exact same state within k steps?
# For fixed gidx, state_ch0 = S0, state_ch1 = S1 = S0 ^ (sm(0) ^ sm(1)).
# Check how many pixels in 2M have next_u32(ch0)[0..3] matching next_u32(ch1)[0..3]!
w1 = get_u32(1, N, 4)
exact_hit = 0
for d1 in range(4):
    for d2 in range(4):
        exact_hit += int(np.sum(w0[:, d1] == w1[:, d2]))
print(f"6. Exact u32 value hits between ch0[0..3] and ch1[0..3] over {N} pixels: {exact_hit} (expected for i.i.d. uniform: {16 * N / (2**32):.3f})")

# 7. 2D FFT spectral whiteness test (detecting periodic patterns / banding / striping)
# Test realistic photo widths (6048 for Z6 24MP, 1024 power-of-2) on both raw draw0 AND Poisson(lam) outputs!
print("7. 2D FFT peak-to-mean power ratio (512x512 patches; expected max for white noise ~ ln(512^2/2) + 0.577 = 12.4, 99.9% threshold ~ 19.3):")
M = 512
for stride in [512, 3024, 6048, 6064]:
    # Extract 512x512 patch with row stride `stride`
    patch = np.empty((M, M), dtype=np.float64)
    for y in range(M):
        row = get_u01(0, M, 1, start_gidx=y * stride)[:, 0].astype(np.float64)
        patch[y, :] = row - 0.5
    spec = np.abs(np.fft.fft2(patch)) ** 2
    spec[0, 0] = 0.0
    mean_p = spec.sum() / (M * M - 1)
    peak_idx = np.unravel_index(np.argmax(spec), spec.shape)
    peak_ratio = spec[peak_idx] / mean_p
    # Also check row means and col means for horizontal/vertical banding
    row_z = (patch.mean(axis=1).std() / (math.sqrt(1.0 / 12.0 / M)) - 1.0) * math.sqrt(2 * M)
    col_z = (patch.mean(axis=0).std() / (math.sqrt(1.0 / 12.0 / M)) - 1.0) * math.sqrt(2 * M)
    print(f"   draw0 stride={stride:4d}: max/mean={peak_ratio:5.2f} at {peak_idx}, row_band_z={row_z:+.2f}, col_band_z={col_z:+.2f}")

# Also test 2D FFT on actual sample_poisson_f32 output at small and large lam!
for lam in [0.01, 0.5, 5.0, 50.0]:
    patch = np.empty((M, M), dtype=np.float64)
    buf = np.empty(M, dtype=np.float64)
    ptr = buf.ctypes.data_as(ctypes.POINTER(ctypes.c_double))
    for y in range(M):
        LIB.sim_poisson_f32(ctypes.c_float(lam), ctypes.c_uint32(0), ctypes.c_uint32(y * 6048), ctypes.c_uint32(M), ptr)
        patch[y, :] = buf - buf.mean()
    spec = np.abs(np.fft.fft2(patch)) ** 2
    spec[0, 0] = 0.0
    mean_p = spec.sum() / (M * M - 1)
    peak_idx = np.unravel_index(np.argmax(spec), spec.shape)
    peak_ratio = spec[peak_idx] / mean_p
    print(f"   Poisson(lam={lam:5.2f}) stride=6048: max/mean={peak_ratio:5.2f} at {peak_idx}")

# 8. Check XOR-neighbor correlation (since splitmix32(layer_seed) ^ splitmix32(gidx) is XOR-combined)
# Test bit-level correlation between ch0 and ch1 on draw 0!
w0_0 = w0[:, 0]
w1_0 = w1[:, 0]
bit_corrs = []
for b in range(32):
    x = ((w0_0 >> b) & 1).astype(np.float64)
    y = ((w1_0 >> b) & 1).astype(np.float64)
    _, z = corr_z(x, y)
    bit_corrs.append(z)
print(f"8. Bit-level ch0 vs ch1 draw0 correlations (32 bits): worst |z| = {max(abs(z) for z in bit_corrs):.2f}")
