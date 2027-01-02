import math
import os
import numpy as np
from PIL import Image
from scipy import stats

CROP_DIR = "/Users/noahhaasis/Projects/negs/.claude/worktrees/blood-port/rust-wip/grain/grain-crops"
OUT_DIR = "/Users/noahhaasis/Projects/negs/.claude/worktrees/blood-port/rust-wip/grain-review"

SCENES = [
    ("bw-dome_kodak_trix", "x3600_y1100", (20, 20, 180, 180)),       # uniform sky patch in B&W Tri-X
    ("colour-negative-sky_kodak_portra_400", "x4500_y900", (50, 50, 550, 350)),  # sky in Portra 400
    ("slide-sky_fujifilm_provia_100f", "x3900_y1150", (50, 50, 550, 350)),       # sky in Provia 100F
]

def load_rgb(scene, coords, variant):
    path = os.path.join(CROP_DIR, f"{scene}_{variant}_{coords}.png")
    return np.asarray(Image.open(path), dtype=np.float64)

def detrend_plane(img2d):
    # Remove smooth 2D quadratic gradient (sky shading) to isolate grain cleanly!
    h, w = img2d.shape
    yy, xx = np.mgrid[0:h, 0:w]
    xn = (xx - w / 2.0) / (w / 2.0)
    yn = (yy - h / 2.0) / (h / 2.0)
    A = np.column_stack([np.ones(h*w), xn.ravel(), yn.ravel(), (xn*xn).ravel(), (xn*yn).ravel(), (yn*yn).ravel()])
    coef, _, _, _ = np.linalg.lstsq(A, img2d.ravel(), rcond=None)
    trend = (A @ coef).reshape(h, w)
    return img2d - trend

def radial_psd(plane):
    h, w = plane.shape
    # Hann window to avoid edge leakage
    wy = np.hanning(h)[:, None]
    wx = np.hanning(w)[None, :]
    win = wy * wx
    F = np.fft.fftshift(np.fft.fft2(plane * win))
    P = np.abs(F) ** 2 / (np.sum(win ** 2))
    cy, cx = h // 2, w // 2
    yy, xx = np.mgrid[0:h, 0:w]
    fy = (yy - cy) / h
    fx = (xx - cx) / w
    fr = np.sqrt(fx * fx + fy * fy)
    bins = np.linspace(0.0, 0.5, 26)
    psd = []
    for i in range(len(bins) - 1):
        m = (fr >= bins[i]) & (fr < bins[i+1])
        psd.append(P[m].mean() if np.any(m) else 0.0)
    return np.array(psd), 0.5 * (bins[:-1] + bins[1:])

def analyze_plane(plane):
    m = plane.mean()
    d = plane - m
    sd = d.std()
    sk = stats.skew(d.ravel())
    ku = stats.kurtosis(d.ravel()) # excess kurtosis
    ac10 = float(np.mean(d[:, :-1] * d[:, 1:]) / (sd * sd))
    ac01 = float(np.mean(d[:-1, :] * d[1:, :]) / (sd * sd))
    ac20 = float(np.mean(d[:, :-2] * d[:, 2:]) / (sd * sd))
    ac40 = float(np.mean(d[:, :-4] * d[:, 4:]) / (sd * sd))
    psd, freqs = radial_psd(d)
    return dict(mean=m, std=sd, skew=sk, kurt=ku, ac10=ac10, ac01=ac01, ac20=ac20, ac40=ac40, psd=psd, freqs=freqs)

print("=== CLAIM 6A: REAL PHOTO CROP ANALYSIS (today-seed0 vs new-thin vs today-seed1) ===")
for scene, coords, (x0, y0, x1, y1) in SCENES:
    print(f"\n--- {scene} (ROI [{x0}:{x1}, {y0}:{y1}], {(x1-x0)*(y1-y0)} px) ---")
    imgs = {v: load_rgb(scene, coords, v) for v in ["today-seed0", "today-seed1", "new-thin"]}
    # Make 4x enlarged side-by-side comparison PNG (150x150 patch zoomed 4x -> 600x600 each, 3 panels)
    zx, zy, zw = (x0 + x1)//2 - 75, (y0 + y1)//2 - 75, 150
    if "bw-dome" in scene:
        # Include dome edge AND sky!
        zx, zy, zw = 120, 40, 150
    panels = []
    for v in ["today-seed0", "new-thin", "today-seed1"]:
        sub = imgs[v][zy:zy+zw, zx:zx+zw].astype(np.uint8)
        pil = Image.fromarray(sub).resize((zw*4, zw*4), Image.Resampling.NEAREST)
        panels.append(np.asarray(pil))
    sep = np.full((zw*4, 6, 3), 255, dtype=np.uint8)
    strip = np.concatenate([panels[0], sep, panels[1], sep, panels[2]], axis=1)
    out_png = os.path.join(OUT_DIR, f"zoom4x_{scene}.png")
    Image.fromarray(strip).save(out_png)
    print(f"  Saved 4x zoom strip (L=today-s0, M=new-thin, R=today-s1): {out_png}")

    # Quantitative metrics on ROI (detrended per channel)
    chs = [0] if "bw-dome" in scene else [0, 1, 2]
    ch_names = ["Y"] if "bw-dome" in scene else ["R", "G", "B"]
    res = {v: {} for v in imgs}
    for v, im in imgs.items():
        roi = im[y0:y1, x0:x1]
        for c, cn in zip(chs, ch_names):
            res[v][cn] = analyze_plane(detrend_plane(roi[:, :, c]))
            res[v][cn]["raw_mean"] = roi[:, :, c].mean()
        if len(chs) == 3:
            r0 = detrend_plane(roi[:, :, 0]).ravel()
            r1 = detrend_plane(roi[:, :, 1]).ravel()
            r2 = detrend_plane(roi[:, :, 2]).ravel()
            res[v]["corr_RG"] = float(np.corrcoef(r0, r1)[0, 1])
            res[v]["corr_RB"] = float(np.corrcoef(r0, r2)[0, 1])
            res[v]["corr_GB"] = float(np.corrcoef(r1, r2)[0, 1])
        else:
            # Verify B&W channel equality
            eq = np.all(im[:, :, 0] == im[:, :, 1]) and np.all(im[:, :, 0] == im[:, :, 2])
            res[v]["bw_exact_eq"] = bool(eq)

    for cn in ch_names:
        s0, s1, th = res["today-seed0"][cn], res["today-seed1"][cn], res["new-thin"][cn]
        psd_diff_seed = np.max(np.abs(s1["psd"] - s0["psd"]) / (s0["psd"] + 1e-12)) * 100
        psd_diff_thin = np.max(np.abs(th["psd"] - s0["psd"]) / (s0["psd"] + 1e-12)) * 100
        psd_rms_seed = np.sqrt(np.mean(((s1["psd"] - s0["psd"]) / (s0["psd"] + 1e-12))**2)) * 100
        psd_rms_thin = np.sqrt(np.mean(((th["psd"] - s0["psd"]) / (s0["psd"] + 1e-12))**2)) * 100
        print(f"  Ch {cn}:")
        print(f"    mean   : s0={s0['raw_mean']:7.3f}  s1={s1['raw_mean']:7.3f} ({s1['raw_mean']-s0['raw_mean']:+.3f})  thin={th['raw_mean']:7.3f} ({th['raw_mean']-s0['raw_mean']:+.3f})")
        print(f"    std    : s0={s0['std']:7.4f}  s1={s1['std']:7.4f} ({(s1['std']/s0['std']-1)*100:+.2f}%)  thin={th['std']:7.4f} ({(th['std']/s0['std']-1)*100:+.2f}%)")
        print(f"    skew   : s0={s0['skew']:+7.4f}  s1={s1['skew']:+7.4f}  thin={th['skew']:+7.4f}")
        print(f"    kurt   : s0={s0['kurt']:+7.4f}  s1={s1['kurt']:+7.4f}  thin={th['kurt']:+7.4f}")
        print(f"    ac10/01: s0={s0['ac10']:.4f}/{s0['ac01']:.4f}  s1={s1['ac10']:.4f}/{s1['ac01']:.4f}  thin={th['ac10']:.4f}/{th['ac01']:.4f}")
        print(f"    ac20/40: s0={s0['ac20']:.4f}/{s0['ac40']:.4f}  s1={s1['ac20']:.4f}/{s1['ac40']:.4f}  thin={th['ac20']:.4f}/{th['ac40']:.4f}")
        print(f"    radPSD : s1 vs s0 rms={psd_rms_seed:.2f}% max={psd_diff_seed:.2f}% | thin vs s0 rms={psd_rms_thin:.2f}% max={psd_diff_thin:.2f}%")
    if len(chs) == 3:
        for k in ["corr_RG", "corr_RB", "corr_GB"]:
            print(f"  {k}: s0={res['today-seed0'][k]:+.4f}  s1={res['today-seed1'][k]:+.4f}  thin={res['new-thin'][k]:+.4f}")
    else:
        print(f"  B&W exact R==G==B: s0={res['today-seed0']['bw_exact_eq']} s1={res['today-seed1']['bw_exact_eq']} thin={res['new-thin']['bw_exact_eq']}")
