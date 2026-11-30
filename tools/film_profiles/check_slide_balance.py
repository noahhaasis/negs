"""How neutral a slide datasheet's characteristic curves are under its own dyes
(docs/adding-film-stocks.md D11, the E-163 note).

For each raw slide packet: the status-A balance of the datasheet's curves where green
is 0.75 over D-min (net of D-min), against the status-A balance of the amounts of the
sheet's own C/M/Y dyes that view as a neutral of visual density 0.75 under D50. The
gap is how far the method's neutral mid-grey (D11 steps 4 and 9) moves each channel
from the sheet. Dyes are used over 400-700 nm, where every sheet draws them.

Usage: python -I check_slide_balance.py <tools/film_profiles> <status_A dir> <raw dir> ..."""
import sys
from pathlib import Path

import numpy as np
from scipy.optimize import fsolve

sys.path.insert(0, sys.argv[1])  # tools/film_profiles (pipeline, neutralise_positive)
import neutralise_positive as npos  # noqa: E402
import pipeline as pl  # noqa: E402

dens_dir = sys.argv[2]
wl = np.arange(400, 701, 1.0)
sa = npos.status_a(dens_dir, wl)
cmf = np.stack([np.interp(wl, pl.WL, pl.CMF[:, k]) for k in range(3)], 1)
spd = np.interp(wl, pl.WL, pl.illuminant_spd("D50"))
W = spd @ cmf / (spd @ cmf[:, 1])


def statusA(D):
    return -np.log10((10 ** -D) @ sa / sa.sum(0))


for raw in sys.argv[3:]:
    raw = Path(raw)
    rd = lambda n: np.interp(wl, *npos.load_csv(raw / f"{n}.csv"), left=np.nan, right=np.nan)  # noqa: E731
    dyes = np.nan_to_num(np.stack([rd("dye_density_c"), rd("dye_density_m"), rd("dye_density_y")], 1))
    curves = [npos.load_csv(raw / f"density_curve_{c}.csv") for c in "rgb"]
    dmin = np.array([c[1].min() for c in curves])
    g = curves[1]
    # exposure where green is 0.75 over D-min, the sheet's balance there
    o = np.argsort(g[0])
    x = np.interp(-0.75, -(g[1][o] - dmin[1]), g[0][o])
    sheet = np.array([np.interp(x, c[0][np.argsort(c[0])], c[1][np.argsort(c[0])]) for c in curves]) - dmin

    def f(a):
        XYZ = (10 ** -(dyes @ a) * spd) @ cmf / (spd @ cmf[:, 1])
        return [XYZ[0] / XYZ[1] - W[0], XYZ[2] / XYZ[1] - W[2], -np.log10(XYZ[1]) - 0.75]
    a = fsolve(f, np.ones(3) * 0.5)
    neut = statusA(dyes @ a)
    print(f"{raw.name:28s} sheet B-G {sheet[2]-sheet[1]:+.3f} R-G {sheet[0]-sheet[1]:+.3f} | "
          f"D50 neutral B-G {neut[2]-neut[1]:+.3f} R-G {neut[0]-neut[1]:+.3f} | "
          f"gap B {sheet[2]-sheet[1]-(neut[2]-neut[1]):+.3f} R {sheet[0]-sheet[1]-(neut[0]-neut[1]):+.3f}")
