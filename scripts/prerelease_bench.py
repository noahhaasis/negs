#!/usr/bin/env python3
"""The pre-release check for large folders (issue #24): runs the GPUI app's
`NEGS_BENCH_TOUR=large` on thousands of hard links to one RAW, with a fresh
profile so thumbnails are still being read and developed throughout, and
compares the result with the last one saved for the same machine.

Not for the development loop: a run takes about two minutes per machine.
Run it before a release and after large changes to the strip, grid,
thumbnails or the UI thread's scheduling.

    # The Mac (or Linux), with a freshly built app:
    scripts/prerelease_bench.py run --app app/target/release/Negs --machine mac

    # The PC over ssh (`ssh pc`), with a GPUI Negs.exe built there:
    scripts/prerelease_bench.py pc --exe 'C:\\Users\\Noah\\Projects\\negs\\app\\target\\release\\Negs.exe'

    # Two results compared, without running anything:
    scripts/prerelease_bench.py compare release/bench/mac/0.22.0.json release/bench/mac/0.21.0.json

Each result is saved as release/bench/<machine>/<version>.json (commit it
with the release) and compared with the newest other result there. Exit
status 1 when something got clearly worse. The UI thread's CPU (per phase
and per sync) is what's gated: it doesn't depend on what else the machine
is doing. Frame times and sync wall times do, so they only warn, and the
report says when the load average was high.
"""

import argparse
import glob
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RESULTS = ROOT / "release" / "bench"
PC_ROOT = r"C:\Users\Noah\.negs\bench-large"
PC_RAWS = r"C:\Users\Noah\Downloads\free_raws"
TASK = "negs-bench-large"

# (phase, metric path, gate, ratio, slack). A value fails (or with gate
# False, warns) when it is above baseline * ratio + slack.
CHECKS = [
    ("large_idle", "ui_cpu_percent", True, 1.5, 3.0),
    ("large_idle_after", "ui_cpu_percent", True, 1.5, 3.0),
    ("large_idle", "syncs_per_s", True, 1.5, 1.0),
    ("large_idle", "sync_cpu_ms.p95", True, 1.5, 3.0),
    ("large_idle_after", "sync_cpu_ms.p95", True, 1.5, 3.0),
    ("large_strip", "sync_cpu_ms.p95", True, 1.5, 3.0),
    ("large_grid", "sync_cpu_ms.p95", True, 1.5, 3.0),
    ("large_strip", "sync_cpu_ms.max", True, 2.0, 10.0),
    ("large_grid", "sync_cpu_ms.max", True, 2.0, 10.0),
    ("large_idle", "sync_ms.max", False, 2.0, 15.0),
    ("large_strip", "interval_ms.p95", False, 1.5, 5.0),
    ("large_strip", "interval_ms.max", False, 2.0, 30.0),
    ("large_grid", "interval_ms.p95", False, 1.5, 5.0),
    ("large_grid", "interval_ms.p99", False, 1.5, 10.0),
    ("large_grid", "interval_ms.max", False, 2.0, 30.0),
    ("large_grid", "over_25ms", False, 1.5, 5.0),
    ("large_open", "interval_ms.p95", False, 1.5, 5.0),
    ("large_open", "interval_ms.max", False, 2.0, 30.0),
    ("large_flight_open", "interval_ms.max", False, 2.0, 15.0),
    ("large_flight_fold", "interval_ms.max", False, 2.0, 15.0),
]


def lookup(result, phase, path):
    value = result.get("phases", {}).get(phase)
    for key in path.split("."):
        if not isinstance(value, dict) or key not in value:
            return None
        value = value[key]
    return value if isinstance(value, (int, float)) else None


def busy(result):
    """Whether the machine had more to do than cores during the run."""
    loads = [l for l in result.get("load_average") or [] if l is not None]
    return bool(loads) and max(loads) > 0.75 * (result.get("cores") or 1)


def compare(current, baseline):
    """Prints the table; returns the number of gated regressions."""
    failures = 0
    print(f"{'phase':18s} {'metric':18s} {'baseline':>9s} {'now':>9s}  verdict")
    for phase, path, gate, ratio, slack in CHECKS:
        now, then = lookup(current, phase, path), lookup(baseline, phase, path)
        if now is None or then is None:
            print(f"{phase:18s} {path:18s} {fmt(then):>9s} {fmt(now):>9s}  missing")
            continue
        limit = then * ratio + slack
        if now <= limit:
            verdict = "ok"
        elif gate:
            verdict, failures = "WORSE (fails)", failures + 1
        else:
            verdict = "worse (warns)"
        print(f"{phase:18s} {path:18s} {fmt(then):>9s} {fmt(now):>9s}  {verdict}")
    for name, result in (("now", current), ("baseline", baseline)):
        if busy(result):
            print(f"note: the machine was busy during the {name} run (load {result.get('load_average')}, "
                  f"{result.get('cores')} cores); frame and wall times are unreliable, CPU times are not")
    if current.get("photographs") != baseline.get("photographs"):
        print(f"note: {current.get('photographs')} photographs now, {baseline.get('photographs')} in the baseline")
    for note in current.get("notes", []):
        if "timed out" in note:
            print(f"note: {note}")
            failures += 1
    return failures


def fmt(value):
    return "-" if value is None else f"{value:.1f}"


def median_of(results):
    """Per numeric leaf, the median over runs (the first run's other values)."""
    def merge(values):
        first = values[0]
        if isinstance(first, dict):
            return {k: merge([v[k] for v in values if isinstance(v, dict) and k in v]) for k in first}
        if isinstance(first, (int, float)) and not isinstance(first, bool) and all(isinstance(v, (int, float)) for v in values):
            return statistics.median(values)
        return first
    merged = merge(results)
    merged["runs"] = len(results)
    return merged


def version_key(path):
    return [int(n) if n.isdigit() else n for n in re.split(r"(\d+)", Path(path).stem)]


def save_and_compare(result, machine, baseline_path):
    folder = RESULTS / machine
    folder.mkdir(parents=True, exist_ok=True)
    out = folder / f"{result.get('version', 'unknown')}.json"
    if baseline_path is None:
        others = sorted((p for p in folder.glob("*.json") if p != out), key=version_key)
        baseline_path = others[-1] if others else (out if out.exists() else None)
    baseline = json.loads(Path(baseline_path).read_text()) if baseline_path else None
    out.write_text(json.dumps(result, indent=2) + "\n")
    print(f"saved {out.relative_to(ROOT)}")
    if baseline is None:
        print("no earlier result for this machine: this one is the baseline")
        return 0
    print(f"compared with {Path(baseline_path).relative_to(ROOT) if Path(baseline_path).is_relative_to(ROOT) else baseline_path}\n")
    return 1 if compare(result, baseline) else 0


def git_sha():
    return subprocess.run(["git", "-C", str(ROOT), "rev-parse", "--short", "HEAD"], capture_output=True, text=True).stdout.strip()


# MARK: Mac and Linux

def default_raw():
    found = sorted(glob.glob(os.path.expanduser("~/Downloads/free_raws/*.ARW")))
    return found[0] if found else None


def folder_of_links(raw, count):
    """`count` hard links to `raw` in ~/.negs/bench-large/photos, kept between runs."""
    photos = Path.home() / ".negs" / "bench-large" / "photos"
    suffix = Path(raw).suffix
    names = [photos / f"{i:04d}{suffix}" for i in range(count)]
    existing = sorted(photos.glob("*")) if photos.exists() else []
    if len(existing) != count or any(not p.samefile(raw) for p in existing[:1]):
        shutil.rmtree(photos, ignore_errors=True)
        photos.mkdir(parents=True)
        for name in names:
            os.link(raw, name)
    return photos


def run_local(args):
    raw = args.raw or default_raw()
    if not raw or not Path(raw).is_file():
        sys.exit("no RAW to link: pass --raw <file>")
    app = Path(args.app).resolve()
    photos = folder_of_links(raw, args.count)
    results = []
    for n in range(args.runs):
        with tempfile.TemporaryDirectory(prefix="negs-bench-large-") as scratch:
            out = Path(scratch) / "bench.json"
            log = Path(scratch) / "app.log"
            env = dict(os.environ, NEGS_BENCH_TOUR="large", NEGS_FRAME_BENCH=str(out), NEGS_PROFILE_DIR=str(Path(scratch) / "profile"),
                       NEGS_ALLOW_MULTIPLE="1")
            env.setdefault("SPEKTRAFILM_ROOT", str(ROOT))
            print(f"run {n + 1}/{args.runs}: {args.count} photographs, fresh profile", flush=True)
            with open(log, "w") as log_file:
                app_run = subprocess.Popen([str(app), str(photos)], env=env, stdout=log_file, stderr=subprocess.STDOUT)
                try:
                    app_run.wait(timeout=660)
                except subprocess.TimeoutExpired:
                    app_run.kill()
            if not out.exists():
                print(log.read_text()[-3000:])
                sys.exit("the app wrote no result")
            results.append(json.loads(out.read_text()))
    result = median_of(results)
    result["sha"] = git_sha()
    return save_and_compare(result, args.machine, args.baseline)


# MARK: The PC

def ssh(command, check=True):
    done = subprocess.run(["ssh", "pc", command], capture_output=True, text=True)
    if check and done.returncode != 0:
        sys.exit(f"ssh pc failed: {command}\n{done.stdout}{done.stderr}")
    return done.stdout


def powershell(script, check=True):
    # -EncodedCommand: no quoting through ssh and cmd.
    import base64
    encoded = base64.b64encode(script.encode("utf-16-le")).decode()
    return ssh(f"powershell -NoProfile -EncodedCommand {encoded}", check)


def run_pc(args):
    raw = args.raw or powershell(f"(Get-ChildItem '{PC_RAWS}' -Filter *.ARW | Sort-Object Name | Select-Object -First 1).FullName").strip()
    if not raw:
        sys.exit("no RAW on the PC to link: pass --raw <file>")
    suffix = Path(raw.replace("\\", "/")).suffix
    powershell(f"""
$photos = '{PC_ROOT}\\photos'
$have = @(Get-ChildItem $photos -ErrorAction SilentlyContinue).Count
if ($have -ne {args.count}) {{
  Remove-Item -Recurse -Force $photos -ErrorAction SilentlyContinue
  New-Item -ItemType Directory -Force $photos | Out-Null
  0..({args.count} - 1) | ForEach-Object {{ New-Item -ItemType HardLink -Path ($photos + '\\' + $_.ToString('0000') + '{suffix}') -Target '{raw}' | Out-Null }}
}}
""")
    subprocess.run(["scp", "-q", str(ROOT / "app/tools/pc_bench.ps1"), f"pc:{PC_ROOT.replace(chr(92), '/')}/pc_bench.ps1"], check=True)
    results = []
    for n in range(args.runs):
        print(f"run {n + 1}/{args.runs} on the PC: {args.count} photographs, fresh profile", flush=True)
        powershell(f"Remove-Item -Recurse -Force '{PC_ROOT}\\profile','{PC_ROOT}\\finished.txt','{PC_ROOT}\\bench-pc.json' -ErrorAction SilentlyContinue", check=False)
        command = f"powershell -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File {PC_ROOT}\\pc_bench.ps1 -Root {PC_ROOT} -Exe {args.exe} -Tour large"
        ssh(f'schtasks /create /it /ru Noah /sc once /st 00:00 /tn {TASK} /f /tr "{command}"')
        try:
            ssh(f"schtasks /run /tn {TASK}")
            deadline = time.time() + 900
            while "True" not in powershell(f"Test-Path '{PC_ROOT}\\finished.txt'", check=False):
                if time.time() > deadline:
                    sys.exit("the PC run didn't finish in 15 minutes")
                time.sleep(10)
        finally:
            ssh(f"schtasks /delete /tn {TASK} /f", check=False)
        text = powershell(f"Get-Content -Raw '{PC_ROOT}\\bench-pc.json'", check=False)
        if not text.strip():
            print(powershell(f"Get-Content -Raw '{PC_ROOT}\\run.log'", check=False)[-3000:])
            sys.exit("the app wrote no result on the PC")
        results.append(json.loads(text))
    result = median_of(results)
    result["sha"] = git_sha()
    return save_and_compare(result, args.machine, args.baseline)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    local = sub.add_parser("run", help="run here (Mac or Linux)")
    local.add_argument("--app", required=True, help="the GPUI Negs binary")
    local.add_argument("--machine", default="mac", help="results folder under release/bench (default mac)")
    pc = sub.add_parser("pc", help="run on the PC over ssh")
    pc.add_argument("--exe", required=True, help="the GPUI Negs.exe on the PC")
    pc.add_argument("--machine", default="pc")
    for p in (local, pc):
        p.add_argument("--raw", help="the RAW to link (default: the first ARW in Downloads/free_raws)")
        p.add_argument("--count", type=int, default=3000)
        p.add_argument("--runs", type=int, default=2, help="the median of this many runs (default 2)")
        p.add_argument("--baseline", help="compare with this result instead of the newest saved one")
    cmp = sub.add_parser("compare", help="compare two results")
    cmp.add_argument("current")
    cmp.add_argument("baseline")
    args = parser.parse_args()
    if args.command == "compare":
        sys.exit(1 if compare(json.loads(Path(args.current).read_text()), json.loads(Path(args.baseline).read_text())) else 0)
    sys.exit(run_local(args) if args.command == "run" else run_pc(args))


if __name__ == "__main__":
    main()
