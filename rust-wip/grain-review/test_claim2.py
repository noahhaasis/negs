import ctypes
import math
import numpy as np
from scipy import stats

LIB = ctypes.CDLL("/Users/noahhaasis/Projects/negs/.claude/worktrees/blood-port/rust-wip/grain-review/wgsl_sim.so")
LIB.sim_poisson_f32.argtypes = [ctypes.c_float, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_uint32, ctypes.POINTER(ctypes.c_double)]
LIB.sim_today_f32.argtypes = [ctypes.c_float, ctypes.c_float, ctypes.c_float, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_uint32, ctypes.POINTER(ctypes.c_double)]
LIB.sim_thin_f32.argtypes = [ctypes.c_float, ctypes.c_float, ctypes.c_float, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_uint32, ctypes.POINTER(ctypes.c_double)]

def check_uniform01():
    print("=== 1. EXACT ENUMERATION OF f32 uniform01 (all 2^24 top-24-bit values) ===")
    k = np.arange(1 << 24, dtype=np.float32)
    u = (k + np.float32(0.5)) * np.float32(1.0 / 16777216.0)
    n_eq_1 = int(np.sum(u >= np.float32(1.0)))
    n_eq_0 = int(np.sum(u <= np.float32(0.0)))
    u_ge_half = u[u >= np.float32(0.5)]
    unique_ge_half = len(np.unique(u_ge_half))
    print(f"  min={u.min():.10e}, max={u.max():.10e}")
    print(f"  count(u == 1.0) = {n_eq_1} (prob = {n_eq_1 / (1<<24):.6e})")
    print(f"  count(u == 0.0) = {n_eq_0}")
    print(f"  mean(u) = {u.astype(np.float64).mean():.12f} (exact 0.5, diff = {u.astype(np.float64).mean() - 0.5:+.3e})")
    print(f"  unique values in [0.5, 1.0]: {unique_ge_half} (out of {1<<23} inputs; expected {1<<23}, actual ~{1<<22} due to +0.5 rounding to even!)")
    # Check exact P(u > exp(-lam)) for tiny lam!
    print("\n  Exact P(X >= 1) in f32 sample_poisson for tiny lam (exact 2^24 enumeration):")
    print(f"  {'lam':>12s} | {'exp(-lam) f32':>14s} | {'exact P(X>=1)':>14s} | {'f32 P(X>=1)':>14s} | {'rel err':>10s}")
    for lam in [1e-8, 2.5e-8, 3e-8, 5e-8, 1e-7, 2e-7, 5e-7, 1e-6, 5e-6, 1e-5, 1e-4, 1e-3, 0.00244]:
        lam32 = np.float32(lam)
        enlam32 = np.exp(-lam32)
        p_f32 = float(np.sum(u > enlam32)) / (1 << 24)
        p_exact = -math.expm1(-float(lam32))
        rel = (p_f32 - p_exact) / p_exact if p_exact > 0 else 0.0
        print(f"  {float(lam32):12.3e} | {float(enlam32):14.10f} | {p_exact:14.6e} | {p_f32:14.6e} | {rel*100:+9.2f}%")

def check_log_factorial_and_rhs():
    print("\n=== 2. f32 log_factorial AND PTRS rhs CANCELLATION ===")
    def log_fact_f32(k):
        k = np.float32(k)
        if k < np.float32(8.0):
            r = np.float32(1.0)
            i = np.float32(2.0)
            while i <= k:
                r = np.float32(r * i)
                i = np.float32(i + np.float32(1.0))
            return np.log(r)
        x = np.float32(k + np.float32(1.0))
        t1 = np.float32(np.float32(x - np.float32(0.5)) * np.log(x))
        t2 = np.float32(t1 - x)
        t3 = np.float32(t2 + np.float32(0.91893853320467274))
        t4 = np.float32(t3 + np.float32(np.float32(1.0) / np.float32(np.float32(12.0) * x)))
        t5 = np.float32(t4 - np.float32(np.float32(1.0) / np.float32(np.float32(360.0) * np.float32(np.float32(x * x) * x))))
        return t5
    for k in [0, 1, 7, 8, 9, 10, 20, 100, 1000, 10000, 100000, 500000]:
        lf32 = float(log_fact_f32(k))
        lf64 = math.lgamma(k + 1)
        print(f"  k={k:7d}: f32={lf32:14.6f} exact={lf64:14.6f} abs_err={lf32-lf64:+.3e}")
    print("\n  PTRS rhs = -lam + k*log(lam) - log_factorial(k) at k = round(lam + 2*sqrt(lam)):")
    for lam in [10, 30, 100, 1000, 10000, 50000, 100000, 300000, 750000, 1500000]:
        k = int(round(lam + 2.0 * math.sqrt(lam)))
        lam32 = np.float32(lam)
        k32 = np.float32(k)
        rhs32 = float(np.float32(np.float32(-lam32 + np.float32(k32 * np.log(lam32))) - log_fact_f32(k)))
        rhs64 = -lam + k * math.log(lam) - math.lgamma(k + 1)
        # Check across k in [lam - 4*sqrt(lam), lam + 4*sqrt(lam)]
        errs = []
        sd = math.sqrt(lam)
        for dk in np.linspace(-4*sd, 4*sd, 81):
            kk = max(0, int(round(lam + dk)))
            kk32 = np.float32(kk)
            r32 = float(np.float32(np.float32(-lam32 + np.float32(kk32 * np.log(lam32))) - log_fact_f32(kk)))
            r64 = -lam + kk * math.log(lam) - math.lgamma(kk + 1)
            errs.append(r32 - r64)
        errs = np.array(errs)
        print(f"  lam={lam:8d}: rhs_err@+2sd={rhs32-rhs64:+.4f}, mean_err={errs.mean():+.4f}, max_abs_err={np.abs(errs).max():.4f} (exp factor {math.exp(np.abs(errs).max()):.3f}x)")

def check_poisson_rates():
    print("\n=== 3. MONTE CARLO ACCURACY OF f32 sample_poisson (N=4,000,000 per rate) ===")
    N = 4_000_000
    buf = np.empty(N, dtype=np.float64)
    ptr = buf.ctypes.data_as(ctypes.POINTER(ctypes.c_double))
    rates = [
        1e-5, 1e-4, 0.001, 0.00244, 0.01, 0.05, 0.2, 1.0, 4.0,
        9.99, 10.0, 10.01, 30.0, 100.0, 1000.0, 10000.0, 50000.0, 100000.0, 300000.0, 750000.0
    ]
    print(f"  {'lam':>10s} | {'mean_z':>7s} | {'var/lam':>8s} | {'skew*sl':>7s} | {'kurt*l':>7s} | {'P0_z':>7s} | {'hi3s_rat':>8s} | {'lo3s_rat':>8s} | {'chi2_z':>7s}")
    for idx, lam in enumerate(rates):
        lam_f = float(np.float32(lam))
        LIB.sim_poisson_f32(ctypes.c_float(lam_f), ctypes.c_uint32(idx * 17 + 3), ctypes.c_uint32(0), ctypes.c_uint32(N), ptr)
        m = buf.mean()
        d = buf - m
        v = np.mean(d * d)
        m3 = np.mean(d ** 3)
        m4 = np.mean(d ** 4)
        mean_z = (m - lam_f) / math.sqrt(lam_f / N)
        var_rat = v / lam_f
        skew_norm = (m3 / (v ** 1.5)) * math.sqrt(lam_f) if v > 0 else float('nan')
        kurt_norm = (m4 / (v * v) - 3.0) * lam_f if v > 0 else float('nan')
        # P(X == 0)
        p0_ex = math.exp(-lam_f)
        p0_obs = np.mean(buf == 0.0)
        p0_sd = math.sqrt(p0_ex * (1.0 - p0_ex) / N) if 0 < p0_ex < 1 else 0.0
        p0_z = (p0_obs - p0_ex) / p0_sd if p0_sd > 1e-12 else float('nan')
        # Tails: P(X >= ceil(lam + 3*sqrt(lam))) and P(X <= floor(lam - 3*sqrt(lam)))
        hi_k = math.ceil(lam_f + 3.0 * math.sqrt(lam_f))
        p_hi_ex = float(stats.poisson.sf(hi_k - 1, lam_f))
        p_hi_obs = float(np.mean(buf >= hi_k))
        hi_rat = p_hi_obs / p_hi_ex if p_hi_ex > 1e-6 else float('nan')
        lo_k = math.floor(lam_f - 3.0 * math.sqrt(lam_f))
        if lo_k >= 0:
            p_lo_ex = float(stats.poisson.cdf(lo_k, lam_f))
            p_lo_obs = float(np.mean(buf <= lo_k))
            lo_rat = p_lo_obs / p_lo_ex if p_lo_ex > 1e-6 else float('nan')
        else:
            lo_rat = float('nan')
        # Chi-squared goodness of fit
        if lam_f <= 2000.0:
            k_lo = max(0, int(math.floor(lam_f - 7.0 * math.sqrt(lam_f) - 5)))
            k_hi = int(math.ceil(lam_f + 7.0 * math.sqrt(lam_f) + 10))
            ks = np.arange(k_lo, k_hi + 1)
            probs = stats.poisson.pmf(ks, lam_f)
            # Clip buf to [k_lo, k_hi]
            clipped = np.clip(buf.astype(np.int64), k_lo, k_hi) - k_lo
            obs = np.bincount(clipped, minlength=len(ks)).astype(np.float64)
            # Adjust edge probabilities
            if k_lo > 0: probs[0] = stats.poisson.cdf(k_lo, lam_f)
            probs[-1] = stats.poisson.sf(k_hi - 1, lam_f)
            exp_c = probs * N
            # Pool bins with expected < 25
            o_pool, e_pool = [], []
            co = ce = 0.0
            for oc, ec in zip(obs, exp_c):
                co += oc; ce += ec
                if ce >= 25.0:
                    o_pool.append(co); e_pool.append(ce)
                    co = ce = 0.0
            if o_pool:
                o_pool[-1] += co; e_pool[-1] += ce
            if len(o_pool) >= 2:
                chi2 = sum((o - e) ** 2 / e for o, e in zip(o_pool, e_pool))
                dof = len(o_pool) - 1
                chi2_z = (chi2 - dof) / math.sqrt(2.0 * dof)
            else:
                chi2_z = float('nan')
        else:
            # Quantile bins (200 equiprobable-ish bins)
            edges = np.unique(stats.poisson.ppf(np.linspace(0.0005, 0.9995, 201), lam_f))
            # Build bin counts
            obs, _ = np.histogram(buf, bins=np.concatenate(([-1e18], edges, [1e18])))
            cdfs = np.concatenate(([0.0], stats.poisson.cdf(edges - 1e-9, lam_f), [1.0]))
            # Better: integer edges: bin i is (edges[i-1], edges[i]]
            cdfs = np.concatenate(([0.0], stats.poisson.cdf(edges, lam_f), [1.0]))
            # numpy histogram uses [a, b), so use edges + 0.5
            obs, _ = np.histogram(buf, bins=np.concatenate(([-1e18], edges + 0.5, [1e18])))
            exp_c = np.diff(cdfs) * N
            mask = exp_c >= 25.0
            chi2 = np.sum((obs[mask] - exp_c[mask]) ** 2 / exp_c[mask])
            dof = int(np.sum(mask)) - 1
            chi2_z = (chi2 - dof) / math.sqrt(2.0 * dof)
        print(f"  {lam_f:10.5g} | {mean_z:+7.2f} | {var_rat:8.5f} | {skew_norm:7.3f} | {kurt_norm:7.2f} | {p0_z:+7.2f} | {hi_rat:8.4f} | {lo_rat:8.4f} | {chi2_z:+7.2f}")

def check_today_vs_thin_extremes():
    print("\n=== 4. HEAD-TO-HEAD f32 TODAY vs THIN vs EXACT POISSON(npp*p/sat) (N=4,000,000) ===")
    N = 4_000_000
    buf_t = np.empty(N, dtype=np.float64)
    buf_n = np.empty(N, dtype=np.float64)
    pt = buf_t.ctypes.data_as(ctypes.POINTER(ctypes.c_double))
    pn = buf_n.ctypes.data_as(ctypes.POINTER(ctypes.c_double))
    cases = [
        ("Tri-X 60MP shadow", 1.93, 0.00127, 0.60),
        ("Tri-X 24MP mid", 12.0, 0.45, 0.60),
        ("Portra400 24MP shadow", 150.0, 0.015, 0.97),
        ("Portra400 24MP high", 150.0, 0.95, 0.97),
        ("CineStill 800T shadow", 0.73, 0.0144, 0.99),
        ("Clamp p=1e-6 npp=50", 50.0, 1e-6, 0.97),
        ("Clamp p=1e-6 npp=5000", 5000.0, 1e-6, 0.97),
        ("Clamp p=1-1e-6 npp=50", 50.0, 1.0 - 1e-6, 0.97),
        ("Pro160C 24MP hi D", 2459.0, 0.99, 0.97),
        ("Pro160C drag hi D", 22133.0, 0.99, 0.97),
        ("Pro160C drag shadow", 22133.0, 0.02, 0.97),
    ]
    print(f"  {'case':22s} | {'lam_th':>9s} | {'T mean_z':>8s} {'T var/l':>8s} | {'N mean_z':>8s} {'N var/l':>8s} | {'T vs N z':>8s}")
    for i, (label, npp, p, gu) in enumerate(cases):
        sat = 1.0 - p * gu * (1.0 - 1e-6)
        lam_ex = npp * p / sat
        LIB.sim_today_f32(ctypes.c_float(npp), ctypes.c_float(p), ctypes.c_float(gu), ctypes.c_uint32(10 + i), ctypes.c_uint32(0), ctypes.c_uint32(N), pt)
        LIB.sim_thin_f32(ctypes.c_float(npp), ctypes.c_float(p), ctypes.c_float(gu), ctypes.c_uint32(10 + i), ctypes.c_uint32(0), ctypes.c_uint32(N), pn)
        mt, vt = buf_t.mean(), buf_t.var()
        mn, vn = buf_n.mean(), buf_n.var()
        se = math.sqrt(lam_ex / N)
        tz = (mt - lam_ex) / se
        nz = (mn - lam_ex) / se
        diff_z = (mn - mt) / math.sqrt((vt + vn) / N) if (vt + vn) > 0 else 0.0
        print(f"  {label:22s} | {lam_ex:9.4g} | {tz:+8.2f} {vt/lam_ex:8.5f} | {nz:+8.2f} {vn/lam_ex:8.5f} | {diff_z:+8.2f}")

check_uniform01()
check_log_factorial_and_rhs()
check_poisson_rates()
check_today_vs_thin_extremes()
