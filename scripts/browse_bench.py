#!/usr/bin/env python3
"""How fast photographs show while stepping through them (issue #40): runs the
GPUI app's `NEGS_BENCH_TOUR=browse` with a fresh profile on copies of the RAWs
in a folder, and reads the render trace.

    scripts/browse_bench.py --app app/target/release/Negs --raws ~/Pictures/roll

For every step it gives the time from the key to the first developed picture
at screen size or larger (a first view from RAW 8 counts: ticket 61), and to the
settled develop; per phase the median and
worst. "dwell" looks at each photograph for 5 s, "back" returns over those every
0.7 s, "quick" goes on past them as fast, "held" holds the key down.
"""

import argparse
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
from pathlib import Path

RAWS = {".nef", ".dng", ".arw", ".raf", ".cr3", ".cr2", ".orf", ".rw2"}


def run(app, folder, count, keep):
    root = Path(tempfile.mkdtemp(prefix="negs-browse-"))
    photos = root / "roll"
    photos.mkdir()
    raws = sorted(p for p in Path(folder).expanduser().iterdir() if p.suffix.lower() in RAWS)[:count]
    if len(raws) < 40:
        sys.exit(f"{len(raws)} RAWs in {folder}: the tour steps over 40")
    for raw in raws:
        # A clone on APFS; a copy elsewhere.
        if subprocess.run(["cp", "-c", str(raw), str(photos)], capture_output=True).returncode:
            shutil.copy2(raw, photos)
    trace = root / "trace.jsonl"
    env = dict(os.environ, NEGS_PROFILE_DIR=str(root / "profile"), NEGS_ALLOW_MULTIPLE="1", NEGS_FRAME_BENCH=str(root / "bench.json"),
               NEGS_BENCH_TOUR="browse", NEGS_RENDER_TRACE=str(trace))
    load = os.getloadavg()[0]
    subprocess.run([str(Path(app).resolve()), str(photos / raws[0].name)], env=env, stdout=subprocess.DEVNULL, stderr=open(root / "log.txt", "w"), timeout=300)
    events = [json.loads(line) for line in open(trace)]
    if keep:
        print("kept", root)
    else:
        shutil.rmtree(root)
    return events, load


def read(events):
    tick = 1000.0 / next(e["qpc_frequency"] for e in events if e["event"] == "start")
    phase, steps, by_generation, commands = None, [], {}, {}
    for e in events:
        at, name = e["qpc"] * tick, e["event"]
        if name == "bench_phase":
            phase = e["phase"]
        elif name == "open" and phase:
            step = {"phase": phase, "at": at, "name": e["name"], "developed": None, "settled": None}
            steps.append(step)
            by_generation[e["generation"]] = step
        elif name in ("exact_shown", "first_view_shown") or (name == "placeholder" and e["developed"]):
            step = by_generation.get(e["generation"])
            if step and step["developed"] is None:
                step["developed"] = at - step["at"]
        elif name == "render_finished" and e.get("shown"):
            step = by_generation.get(e["generation"])
            if step:
                if step["developed"] is None:
                    step["developed"] = at - step["at"]
                if e["kind"] == "settled" and step["settled"] is None:
                    step["settled"] = at - step["at"]
        elif name == "helper_send" and phase:
            commands[(phase, e["command"])] = commands.get((phase, e["command"]), 0) + 1
    return steps, commands


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--app", required=True)
    parser.add_argument("--raws", required=True)
    parser.add_argument("--count", type=int, default=48)
    parser.add_argument("--keep", action="store_true", help="keep the scratch folder (trace, profile)")
    args = parser.parse_args()
    events, load = run(args.app, args.raws, args.count, args.keep)
    steps, commands = read(events)
    print(f"load {load:.1f}")
    for phase in ("dwell", "back", "quick", "held"):
        of = [s for s in steps if s["phase"] == phase]
        if phase == "held":
            of = of[-1:]
        for what in ("developed", "settled"):
            shown = [s[what] for s in of if s[what] is not None]
            text = f"median {statistics.median(shown):6.0f} ms  worst {max(shown):6.0f} ms" if shown else "never"
            print(f"{phase:6s} {what:10s} {len(shown):2d}/{len(of):2d}  {text}")
        print("       helper:", ", ".join(f"{n} {c}" for (p, c), n in sorted(commands.items()) if p == phase) or "nothing")


if __name__ == "__main__":
    main()
