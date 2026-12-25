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
    "kodak_portra_endura", "kodak_supra_endura", "ilford_mgrc_deluxe_grade2",
]
KEYS = ["defaults", "color_filters", "preset_kept", "preset_groups", "preset_joined", "preset_not_from_negative"]


def ask(command):
    done = subprocess.run(
        [root / "target/release/spektrafilm-native", "--data-dir", root / "data"],
        input=json.dumps({"id": 1, **command}) + "\n", capture_output=True, text=True, check=True,
    )
    answer = json.loads(done.stdout.splitlines()[0])
    if "result" not in answer:
        raise SystemExit(answer)
    return answer["result"]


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

out = test / "resources/preset_catalog.json"
out.parent.mkdir(exist_ok=True)
out.write_text(json.dumps(fixture, indent=1, sort_keys=True, ensure_ascii=False) + "\n")
print(out, out.stat().st_size)
