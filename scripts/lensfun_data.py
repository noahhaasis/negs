#!/usr/bin/env python3
"""Rebuild data/lensfun/lensfun.json from a lensfun checkout.

    git clone --depth 1 https://github.com/lensfun/lensfun /tmp/lensfun
    python3 scripts/lensfun_data.py /tmp/lensfun

Only the format changes: every number is written as lensfun's XML has it. What
Negs has no use for is left out (lenses without a calibration, the generic
lenses, crops, fields of view, `real-focal`, which cancels out). The result
stays under lensfun's licence, CC BY-SA 3.0; see data/lensfun/README.md.
"""

import json
import pathlib
import subprocess
import sys
import xml.etree.ElementTree as ET

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "data/lensfun"
DISTORTION = {"poly3": ["k1"], "poly5": ["k1", "k2"], "ptlens": ["a", "b", "c"]}
TCA = {"linear": ["kr", "kb"], "poly3": ["vr", "vb", "cr", "cb", "br", "bb"]}
# lensfun's own defaults for terms a calibration leaves out.
DEFAULTS = {"vr": "1", "vb": "1", "kr": "1", "kb": "1"}


class Number(float):
    """A number written exactly as the source spells it."""

    def __new__(cls, text):
        number = super().__new__(cls, text)
        number.text = text.strip()
        # JSON has no ".5", "+1", "1." or leading zeros.
        try:
            if json.loads(number.text) != float(number):
                raise ValueError
        except ValueError:
            number.text = float.__repr__(number)
        return number


def dump(value):
    if isinstance(value, Number):
        return value.text
    if isinstance(value, dict):
        return "{" + ",".join(f"{json.dumps(k)}:{dump(v)}" for k, v in value.items()) + "}"
    if isinstance(value, list):
        return "[" + ",".join(map(dump, value)) + "]"
    return json.dumps(value, ensure_ascii=False)


def texts(element, tag):
    """The untranslated name first, then the others, without repeats."""
    found = [(e.get("lang"), " ".join((e.text or "").split())) for e in element.findall(tag)]
    found.sort(key=lambda t: t[0] is not None)
    return list(dict.fromkeys(name for lang, name in found if name and lang in (None, "en")))


def rows(calibration, tag, models):
    """(model, rows): one model per lens, the first, as lensfun reads it."""
    model, out = None, []
    for e in calibration.findall(tag):
        kind = e.get("model")
        if kind not in models:
            sys.exit(f"unknown {tag} model {kind!r}")
        model = model or kind
        if kind == model:
            out.append([Number(e.get("focal"))] + [Number(e.get(k, DEFAULTS.get(k, "0"))) for k in models[kind]])
    return model, out


def main():
    source = pathlib.Path(sys.argv[1])
    mounts, cameras, lenses = {}, [], []
    for path in sorted((source / "data/db").glob("*.xml")):
        root = ET.parse(path).getroot()
        if root.get("version") != "2":
            sys.exit(f"{path.name}: database version {root.get('version')}, not 2")
        for m in root.findall("mount"):
            mounts[m.findtext("name").strip()] = [c.text.strip() for c in m.findall("compat")]
        for c in root.findall("camera"):
            cameras.append({"makers": texts(c, "maker"), "models": texts(c, "model") + texts(c, "variant"),
                            "mount": c.findtext("mount").strip(), "crop": Number(c.findtext("cropfactor"))})
        if path.name == "generic.xml":
            continue
        for l in root.findall("lens"):
            calibrations = l.findall("calibration")
            if not calibrations:
                continue
            if len(calibrations) > 1 or calibrations[0].attrib or l.find("center") is not None:
                sys.exit(f"{texts(l, 'model')}: several calibrations or an off-centre axis; the reader needs work")
            lens = {"makers": texts(l, "maker"), "models": texts(l, "model"),
                    "mounts": [m.text.strip() for m in l.findall("mount")], "crop": Number(l.findtext("cropfactor"))}
            if l.find("aspect-ratio") is not None:
                a, _, b = l.findtext("aspect-ratio").partition(":")
                lens["aspect"] = float(a) / float(b or 1)
            for tag in ("focal", "aperture"):
                e = l.find(tag)
                if e is not None:
                    low = e.get("value") or e.get("min")
                    lens[tag] = [Number(low), Number(e.get("value") or e.get("max") or low)]
            for key, tag, models in (("distortion", "distortion", DISTORTION), ("tca", "tca", TCA)):
                model, found = rows(calibrations[0], tag, models)
                if found:
                    lens[key] = {"model": model, "rows": found}
            vignetting = [[Number(e.get(k, "0")) for k in ("focal", "aperture", "distance", "k1", "k2", "k3")]
                          for e in calibrations[0].findall("vignetting") if e.get("model") == "pa"]
            if vignetting:
                lens["vignetting"] = vignetting
            if any(k in lens for k in ("distortion", "tca", "vignetting")):
                lenses.append(lens)
    git = lambda *a: subprocess.run(["git", "-C", source, *a], capture_output=True, text=True, check=True).stdout.strip()
    head = {"source": "https://github.com/lensfun/lensfun", "commit": git("rev-parse", "HEAD"),
            "date": git("log", "-1", "--format=%cs"), "license": "CC BY-SA 3.0"}
    OUT.mkdir(parents=True, exist_ok=True)
    lists = {"mounts": [[k, *v] for k, v in mounts.items()], "cameras": cameras, "lenses": lenses}
    # One entry a line, so an update's diff can be read.
    body = [f'"{k}":[\n' + ",\n".join(map(dump, v)) + "\n]" for k, v in lists.items()]
    (OUT / "lensfun.json").write_text("{" + dump(head)[1:-1] + ",\n" + ",\n".join(body) + "}\n")
    (OUT / "LICENSE.txt").write_bytes((source / "data/COPYING.CC_BY-SA_3.0").read_bytes())
    print(f"{len(mounts)} mounts, {len(cameras)} cameras, {len(lenses)} lenses, {(OUT / 'lensfun.json').stat().st_size} bytes")


main()
