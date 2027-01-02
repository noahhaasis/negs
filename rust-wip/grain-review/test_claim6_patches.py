import ctypes
import json
import math
import os
import tomllib
import numpy as np
from PIL import Image
from scipy import ndimage, stats

LIB = ctypes.CDLL("/Users/noahhaasis/Projects/negs/.claude/worktrees/blood-port/rust-wip/grain-review/wgsl_sim.so")
LIB.sim_today_f32.argtypes = [ctypes.c_float, ctypes.c_float, ctypes.c_float, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_uint32, ctypes.POINTER(ctypes.c_double)]
LIB.sim_thin_f32.argtypes = [ctypes.c_float, ctypes.c_float, ctypes.c_float, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_uint32, ctypes.POINTER(ctypes.c_double)]

DATA_DIR = "/Users/noahhaasis/Projects/negs/.claude/worktrees/blood-port/rust-wip/grain/data"
CROP_DIR = "/Users/noahhaasis/Projects/negs/.claude/worktrees/blood-port/rust-wip/grain/grain-crops"

# 1. Pure sky ROI on Provia 100F (y in 10..140, x in 50..550 -> pure blue sky, no clouds/buildings)
print("=== CLAIM 6A (REFINED): PROVIA 100F PURE SKY ROI [50:550, 10:140] ===")
def detrend(img2d):
    h, w = img2d.shape
    yy, xx = np.mgrid[0:h, 0:w]
    xn = (xx - w / 2.0) / (w / 2.0)
    yn = (yy - h / 2.0) / (h / 2.0)
    A = np.column_stack([np.ones(h*w), xn.ravel(), yn.ravel(), (xn*xn).ravel(), (xn*yn).ravel(), (yn*yn).ravel()])
    coef, _, _, _ = np.linalg.lstsq(A, img2d.ravel(), rcond=None)
    return img2d - (A @ coef).reshape(h, w)

def radial_psd(plane):
    h, w = plane.shape
    win = np.hanning(h)[:, None] * np.hanning(w)[None, :]
    F = np.fft.fftshift(np.fft.fft2(plane * win))
    P = np.abs(F) ** 2 / np.sum(win ** 2)
    cy, cx = h // 2, w // 2
    yy, xx = np.mgrid[0:h, 0:w]
    fr = np.sqrt(((xx - cx) / w) ** 2 + ((yy - cy) / h) ** 2)
    bins = np.linspace(0.0, 0.5, 21)
    return np.array([P[(fr >= bins[i]) & (fr < bins[i+1])].mean() for i in range(len(bins) - 1)])

prov = {v: np.asarray(Image.open(os.path.join(CROP_DIR, f"slide-sky_fujifilm_provia_100f_{v}_x3900_y1150.png")), dtype=np.float64)[10:140, 50:550]
        for v in ["today-seed0", "today-seed1", "new-thin"]}
for c, cn in enumerate(["R", "G", "B"]):
    ds = {v: detrend(prov[v][:, :, c]) for v in prov}
    s = {v: (prov[v][:, :, c].mean(), ds[v].std(), stats.skew(ds[v].ravel()), stats.kurtosis(ds[v].ravel()),
             float(np.mean(ds[v][:, :-1] * ds[v][:, 1:]) / ds[v].var()), radial_psd(ds[v])) for v in prov}
    p_s1 = np.sqrt(np.mean(((s["today-seed1"][5] - s["today-seed0"][5]) / s["today-seed0"][5])**2)) * 100
    p_th = np.sqrt(np.mean(((s["new-thin"][5] - s["today-seed0"][5]) / s["today-seed0"][5])**2)) * 100
    print(f"  Ch {cn}: mean s0={s['today-seed0'][0]:.3f} s1={s['today-seed1'][0]:.3f} th={s['new-thin'][0]:.3f} | "
          f"std s0={s['today-seed0'][1]:.4f} s1={s['today-seed1'][1]:.4f} ({(s['today-seed1'][1]/s['today-seed0'][1]-1)*100:+.2f}%) th={s['new-thin'][1]:.4f} ({(s['new-thin'][1]/s['today-seed0'][1]-1)*100:+.2f}%) | "
          f"skew {s['today-seed0'][2]:+.3f}/{s['today-seed1'][2]:+.3f}/{s['new-thin'][2]:+.3f} | "
          f"kurt {s['today-seed0'][3]:+.3f}/{s['today-seed1'][3]:+.3f}/{s['new-thin'][3]:+.3f} | "
          f"ac10 {s['today-seed0'][4]:.4f}/{s['today-seed1'][4]:.4f}/{s['new-thin'][4]:.4f} | "
          f"PSD_rms s1={p_s1:.2f}% th={p_th:.2f}%")
for name, c1, c2 in [("RG", 0, 1), ("RB", 0, 2), ("GB", 1, 2)]:
    cs = [float(np.corrcoef(detrend(prov[v][:, :, c1]).ravel(), detrend(prov[v][:, :, c2]).ravel())[0, 1]) for v in ["today-seed0", "today-seed1", "new-thin"]]
    print(f"  corr_{name}: s0={cs[0]:+.4f} s1={cs[1]:+.4f} thin={cs[2]:+.4f}")

# 2. Independent full-stage flat-patch test across 3 film types x 5 densities x 20 seeds (256x256 patches)
# Including mean, std, skew, excess kurtosis, ac10, radial PSD, channel correlations, and MDE!
print("\n=== CLAIM 6B: INDEPENDENT FULL-STAGE FLAT PATCH SIMULATION (256x256, 20 seeds/group) ===")
with open(os.path.join(DATA_DIR, "presets/grain.toml"), "rb") as f:
    PRESETS = tomllib.load(f)

def load_film_params(stock, px_um=6.0):
    with open(os.path.join(DATA_DIR, f"profiles/{stock}.json")) as f:
        prof = json.load(f)
    info = prof["info"]
    bw = info.get("channel_model") in ("mono", "bw") or "bw" in info.get("type", "")
    pos = "positive" in info.get("type", "")
    cls_def = PRESETS["defaults"]["bw" if bw else "color"]["positive" if pos else "negative"]
    st = PRESETS[stock]
    def get3(k, default):
        v = st.get(k, cls_def.get(k, default))
        arr = [float(v[i]) if i < len(v) else float(v[-1]) for i in range(3)]
        return [arr[0]]*3 if (bw and k != "particle_scale_sublayers") else arr
    rms = get3("rms_granularity", [6,8,10])
    dmin = get3("density_min", [0.03]*3)
    unif = get3("uniformity", [0.97]*3)
    scales = get3("particle_scale_sublayers", [1.0, 0.4, 0.25])
    dcl = prof["data"]["density_curves_layers"]
    n_s = len(dcl)
    n_l = len(dcl[0])
    if isinstance(dcl[0][0], list):
        layers = np.array([[[float(x) if x is not None else np.nan for x in (dcl[s][l]*3 if len(dcl[s][l])==1 else dcl[s][l])] for l in range(n_l)] for s in range(n_s)])
    else:
        layers = np.array([[[float(x) if x is not None else np.nan]*3 for x in dcl[s]] for s in range(n_s)])
    dmax_c = np.nanmax(layers, axis=0) # [n_l, 3]
    tot = dmax_c.sum(axis=0)
    fracs = dmax_c / tot[None, :]
    dmin_l = fracs * np.array(dmin)[None, :]
    dmax_l = dmax_c + dmin_l
    sc = np.array([scales[min(l, 2)] for l in range(n_l)])
    coarsest = np.zeros(3)
    for c in range(3):
        peak = -1e9
        for s in range(n_s):
            val = 0.0
            for l in range(n_l):
                if fracs[l, c] == 0: continue
                lv = 0.0 if np.isnan(layers[s, l, c]) else layers[s, l, c]
                da = lv + dmin_l[l, c]
                val += (sc[l] / fracs[l, c]) * da * (dmax_l[l, c] - unif[c] * da)
            peak = max(peak, val)
        sig = rms[c] / 1000.0
        coarsest[c] = sig * sig * (math.pi * 24.0 * 24.0) / max(peak, 1e-9)
    npp = (px_um * px_um) * fracs / (coarsest[None, :] * sc[:, None])
    return dict(stock=stock, bw=bw, pos=pos, layers=layers, dmin=dmin, dmin_l=dmin_l, dmax_l=dmax_l, npp=npp, unif=unif)

def run_full_grain_patch(fp, at_frac, method, base_seed, size=256):
    # Pick sample index along total curve at `at_frac` of max total density
    n_l = fp["layers"].shape[1]
    total_curve = np.nansum(fp["layers"], axis=1) # [n_s, 3]
    buf = np.empty(size * size, dtype=np.float64)
    ptr = buf.ctypes.data_as(ctypes.POINTER(ctypes.c_double))
    out = np.zeros((size, size, 3), dtype=np.float64)
    chs = [0] if fp["bw"] else [0, 1, 2]
    blur_px = 0.89
    usm_sigma = 0.7
    usm_amt = 1.5
    dye_um = 2.0
    for c in chs:
        target = at_frac * np.nanmax(total_curve[:, c])
        # Find nearest sample
        idx = int(np.argmin(np.abs(total_curve[:, c] - target)))
        acc = np.zeros((size, size), dtype=np.float64)
        for l in range(n_l):
            dl = float(fp["layers"][idx, l, c])
            if math.isnan(dl): dl = 0.0
            d_in = dl + fp["dmin_l"][l, c]
            dmax = fp["dmax_l"][l, c]
            npp = fp["npp"][l, c]
            gu = fp["unif"][c]
            p = max(1e-6, min(1.0 - 1e-6, d_in / dmax))
            sat = 1.0 - p * gu * (1.0 - 1e-6)
            od = dmax / npp
            layer_seed = c + l * 10 + base_seed
            if method == "today":
                LIB.sim_today_f32(ctypes.c_float(npp), ctypes.c_float(p), ctypes.c_float(gu), layer_seed, 0, size * size, ptr)
            else:
                LIB.sim_thin_f32(ctypes.c_float(npp), ctypes.c_float(p), ctypes.c_float(gu), layer_seed, 0, size * size, ptr)
            plane = (buf * (od * sat)).reshape(size, size)
            dye_sig = dye_um * math.sqrt(od)
            if dye_sig > 0.0:
                plane = ndimage.gaussian_filter(plane, sigma=dye_sig, mode="reflect")
            acc += plane
        # Pixel blur
        acc = ndimage.gaussian_filter(acc, sigma=blur_px, mode="reflect")
        # Multiplicative USM
        acc = np.maximum(acc, 0.0)
        g = ndimage.gaussian_filter(acc, sigma=usm_sigma, mode="reflect")
        mass = acc.sum()
        eps = 1e-6
        sharp = np.where(acc <= 0.0, 0.0, np.power(np.maximum(acc, eps), 1.0 + usm_amt) / np.power(np.maximum(g, eps), usm_amt))
        s_sum = sharp.sum()
        if s_sum > 0:
            sharp *= (mass / s_sum)
        acc = sharp - fp["dmin"][c]
        out[:, :, c] = acc
    if fp["bw"]:
        out[:, :, 1] = out[:, :, 0]
        out[:, :, 2] = out[:, :, 0]
    return out

def patch_metrics(img, bw):
    m = []
    # Ch 0 stats: mean, std, skew, kurt, ac10, ac20, psd_lo (f<0.15), psd_mid (0.15..0.35), psd_hi (0.35..0.5)
    p0 = img[:, :, 0]
    d = p0 - p0.mean()
    sd = d.std()
    psd = radial_psd(d)
    ac10 = float(np.mean(d[:, :-1] * d[:, 1:]) / (sd * sd))
    ac20 = float(np.mean(d[:, :-2] * d[:, 2:]) / (sd * sd))
    corr_rg = 1.0 if bw else float(np.corrcoef(img[:, :, 0].ravel(), img[:, :, 1].ravel())[0, 1])
    return np.array([
        p0.mean(), sd, stats.skew(d.ravel()), stats.kurtosis(d.ravel()),
        ac10, ac20, psd[:6].mean(), psd[6:14].mean(), psd[14:].mean(), corr_rg
    ])

MET_NAMES = ["mean", "std", "skew", "kurt", "ac10", "ac20", "psd_lo", "psd_mid", "psd_hi", "corr_RG"]
SEEDS = 20
for stock in ["kodak_portra_400", "fujifilm_provia_100f", "kodak_trix"]:
    fp = load_film_params(stock, px_um=6.0)
    print(f"\n--- {stock} (24MP 6um, {SEEDS} seeds/group) ---")
    for at in [0.005, 0.1, 0.35, 0.7, 0.99]:
        t0 = np.array([patch_metrics(run_full_grain_patch(fp, at, "today", 1000 * s), fp["bw"]) for s in range(SEEDS)])
        t1 = np.array([patch_metrics(run_full_grain_patch(fp, at, "today", 1000 * (100 + s)), fp["bw"]) for s in range(SEEDS)])
        th = np.array([patch_metrics(run_full_grain_patch(fp, at, "thin",  1000 * (200 + s)), fp["bw"]) for s in range(SEEDS)])
        # Two-sample z-scores: held-out today (t1 vs t0) and thin (th vs t0)
        se_h = np.sqrt((t0.var(axis=0, ddof=1) + t1.var(axis=0, ddof=1)) / SEEDS)
        se_n = np.sqrt((t0.var(axis=0, ddof=1) + th.var(axis=0, ddof=1)) / SEEDS)
        z_h = np.where(se_h > 1e-12, (t1.mean(axis=0) - t0.mean(axis=0)) / se_h, 0.0)
        z_n = np.where(se_n > 1e-12, (th.mean(axis=0) - t0.mean(axis=0)) / se_n, 0.0)
        # Minimum detectable relative effect (at 3*SE, ~99.7% / 80% power ~ 2.8*SE) for std and psd_mid:
        mde_std = 2.8 * se_n[1] / t0[:, 1].mean() * 100
        mde_psd = 2.8 * se_n[7] / t0[:, 7].mean() * 100
        rel_std = (th[:, 1].mean() / t0[:, 1].mean() - 1.0) * 100
        rel_psd = (th[:, 7].mean() / t0[:, 7].mean() - 1.0) * 100
        worst_i = int(np.argmax(np.abs(z_n)))
        print(f"  D={at:5.3f} | std={t0[:,1].mean():.5f} (thin {rel_std:+.2f}%, MDE={mde_std:.2f}%) | "
              f"skew={t0[:,2].mean():+.3f}/{th[:,2].mean():+.3f} kurt={t0[:,3].mean():+.3f}/{th[:,3].mean():+.3f} | "
              f"psd_mid {rel_psd:+.2f}% (MDE={mde_psd:.2f}%) | max|z| held={np.abs(z_h).max():.2f} thin={np.abs(z_n).max():.2f} ({MET_NAMES[worst_i]})")
