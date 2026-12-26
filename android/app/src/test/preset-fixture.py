#!/usr/bin/env python3
"""Writes resources/preset_catalog.json, the preset tests' catalog, from the engine.

From the repo root:
    cargo build --release -p spektrafilm-native
    python3 -I android/app/src/test/preset-fixture.py
"""
import json
import subprocess
from pathlib import Path

test = Path(__file__).resolve().parent
root = test.parents[3]
STOCKS = [
    "kodak_portra_400", "kodak_ektachrome_100", "ilford_hp5_plus",
    "kodak_portra_endura", "kodak_supra_endura", "ilford_mgrc_deluxe_grade2", "kodak_2302",
]
KEYS = ["defaults", "color_filters", "preset_groups", "preset_joined", "preset_not_from_negative"]


def ask_all(commands):
    """The engine's answers to the commands, asked of one helper."""
    done = subprocess.run(
        [root / "target/release/spektrafilm-native", "--data-dir", root / "data"],
        input="".join(json.dumps({"id": i, **c}) + "\n" for i, c in enumerate(commands)),
        capture_output=True, text=True, check=True,
    )
    answers = [json.loads(line) for line in done.stdout.splitlines()]
    answers = {a["id"]: a for a in answers if "result" in a or "error" in a}
    for i in range(len(commands)):
        if "result" not in answers.get(i, {}):
            raise SystemExit(f"{commands[i]['command']}: {answers.get(i)}")
    return [answers[i]["result"] for i in range(len(commands))]


def ask(command):
    return ask_all([command])[0]


catalog = ask({"command": "catalog"})
fixture = {key: catalog[key] for key in KEYS}
fixture["profiles"] = [p for stock in STOCKS for p in catalog["profiles"] if p["id"] == stock]

# The params after applying a preset saved from the defaults: the engine
# writes the stocks' own values out.
fixture["applied"] = {}
for film, paper in [("kodak_portra_400", "kodak_portra_endura"), ("ilford_hp5_plus", "ilford_mgrc_deluxe_grade2")]:
    stocks = {"film": film, "paper": paper}
    text = ask({"command": "preset_export", "params": catalog["defaults"], **stocks})["text"]
    fixture["applied"][film] = ask({"command": "preset_import", "text": text, "params": catalog["defaults"], **stocks})["params"]

# What the engine saves, for "every setting a preset saves has a row" (web
# checks/preset-edits.test.mjs): each setting changed in turn on some
# photographs, everything ticked, and the changes that leave the file as it was.
NEGATIVE_ROUTE = "input > convert-film > print > scan"
OTHER_STRINGS = {
    "io.raw_white_balance.mode": "custom", "camera.auto_exposure_method": "matrix", "camera.color_filter": "hoya_y2",
    "camera.diffusion_filter.filter_family": "cinebloom", "enlarger.diffusion_filter.filter_family": "cinebloom",
    "enlarger.illuminant": "D65", "lab_scan.scanner": "noritsu", "lab_scan.auto": "color",
    "io.input_gamut_compress.algorithm": "off", "io.input_gamut_compress.boundary": "locus",
    "io.input_gamut_compress.center": "reference", "io.output_gamut_compress.algorithm": "aces_rgc",
    "settings.rgb_to_raw_method": "mallett2019",
}
PHOTOGRAPHS = [
    # No lab scanner and no vignette, then both.
    ("kodak_portra_400", "kodak_portra_endura", {}),
    ("kodak_portra_400", "kodak_portra_endura", {"lab_scan.active": True, "vignette.amount": -30}),
    # Black and white, on a paper with development times too.
    ("ilford_hp5_plus", "kodak_2302", {"lab_scan.active": True}),
    ("kodak_portra_400", "kodak_portra_endura", {"workflow.route": NEGATIVE_ROUTE}),
]
# Values every film or paper has its own of.
OWN = [f"film_render.grain.{k}" for k in ("rms_granularity", "density_min", "uniformity", "particle_scale_sublayers")] + [
    f"film_render.dir_couplers.gamma_{k}" for k in ("samelayer_rgb", "interlayer_r_to_gb", "interlayer_g_to_rb", "interlayer_b_to_rg")
] + ["film_render.halation.halation_strength", "film_render.halation.halation_first_sigma_um"]

profiles = {p["id"]: p for p in fixture["profiles"]}


def get(value, path):
    for key in path.split("."):
        value = value[int(key)] if isinstance(value, list) else (value or {}).get(key)
    return value


def with_value(params, path, value):
    out = json.loads(json.dumps(params))
    *parents, key = path.split(".")
    node = out
    for parent in parents:
        node = node[parent]
    node[key] = value
    return out


def another(path, value):
    """A value other than `value`, that the setting at `path` can hold."""
    if isinstance(value, bool):
        return not value
    if isinstance(value, (int, float)):
        return value + (1 if path.endswith("halation_n_bounces") else 0.25)
    if isinstance(value, str):
        return OTHER_STRINGS[path]
    if path == "lab_scan.tuning.sat_in_film":
        return False
    if path.endswith("_tint"):
        return [0.1, 0, -0.1]
    if path.startswith("lab_scan."):
        return 0.5
    assert path.endswith("development_time"), path
    return 9.25


def leaves(value, path=""):
    if isinstance(value, dict):
        return [leaf for k, v in value.items() for leaf in leaves(v, f"{path}.{k}" if path else k)]
    return [path]


def under(path, prefix):
    return path == prefix or path.startswith(prefix + ".")


# The groups' settings but the paper's (the sheet's own rows), and whatever
# else a preset doesn't keep.
grouped = {path for g in catalog["preset_groups"] for path in g["paths"]}
settings = [path for g in catalog["preset_groups"] if g["id"] != "paper" for path in g["paths"]]
settings += [path for path in leaves(catalog["defaults"])
             if path not in grouped and not any(under(path, kept) for kept in catalog["preset_kept"])]

# A change's name is its path, or an array element's: each on its own.
changes = {}
for path in settings:
    module = path.split(".")
    current = get(catalog["defaults"], path)
    if current is None and module[0] == "film_render":
        current = get(profiles["kodak_portra_400"], ".".join(module[1:]))
    if isinstance(current, list):
        for i, v in enumerate(current):
            changed = current[:i] + [another(f"{path}.{i}", v)] + current[i + 1:]
            changes[f"{path}.{i}"] = [path, changed]
    else:
        changes[path] = [path, another(path, current)]

everything = {"film": True, "paper": True, **{g: {"except": []} for g in ("lab", "scan", "white_balance", "prep", "vignette")}}
fixture["saves"] = {"changes": changes, "photographs": []}
for film, paper, base in PHOTOGRAPHS:
    start = catalog["defaults"]
    for path, value in base.items():
        start = with_value(start, path, value)
    # The stocks' own values, written out: a film change or a whole preset.
    own = {f"{path} as the film's": [path, get(profiles[film], path.removeprefix("film_render."))] for path in OWN}
    for side, stock in (("film_render", film), ("print_render", paper)):
        time = profiles[stock]["default_development_time"]
        if time is not None:
            own[f"{side}.development_time as the stock's"] = [f"{side}.development_time", time]
    tried = {**changes, **own}
    texts = [r["text"] for r in ask_all([
        {"command": "preset_export", "film": film, "paper": paper, "selection": everything, "params": params}
        for params in [start] + [with_value(start, path, value) for path, value in tried.values()]
    ])]
    fixture["saves"]["photographs"].append({
        "film": film, "paper": paper, "base": base, "own": own,
        "unsaved": sorted(name for name, text in zip(tried, texts[1:]) if text == texts[0]),
    })

out = test / "resources/preset_catalog.json"
out.parent.mkdir(exist_ok=True)
out.write_text(json.dumps(fixture, indent=1, sort_keys=True, ensure_ascii=False) + "\n")
print(out, out.stat().st_size)
