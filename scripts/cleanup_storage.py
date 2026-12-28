#!/usr/bin/env python3
"""Preview or remove known disposable outputs in the current checkout.

Run with builds stopped. Defaults to a dry run; --apply deletes the listed paths.
Release packages, RAW inputs, source, logs, measurements, and dirty or unmerged
worktrees are left alone. --debug also removes complete Cargo debug builds.
--sweep [DAYS] also runs cargo-sweep on each workspace's target/, deleting Cargo
artifacts unused for DAYS days (default 1). --worktrees also removes clean
worktrees under .claude/worktrees/ whose HEAD is already merged into main.
"""

import argparse
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]
WORKSPACES = (
    Path("."),
    Path("app"),
    Path("crates/negs-app"),
    Path("crates/negs-sheet"),
)


def safe_path(root, path):
    """Never traverse a symlink outside the checkout's generated directories."""
    current = root
    for part in path.relative_to(root).parts:
        current = current / part
        if current.is_symlink():
            return False
    return True


def candidates(root, debug=False):
    paths = []
    for workspace in WORKSPACES:
        target = root / workspace / "target"
        if not safe_path(root, target) or not target.exists():
            continue
        if debug:
            paths.append(target / "debug")
        else:
            paths.append(target / "debug/incremental")
        paths.append(target / "release/incremental")
    target = root / "target"
    if safe_path(root, target):
        package = target / "macos-app"
        if safe_path(root, package):
            for pattern in ("verify.*", "dmg.*", "package.*"):
                paths.extend(p for p in package.glob(pattern) if p.is_dir())
        for name in ("memory-study", "speed-study"):
            study = target / name
            if safe_path(root, study):
                for pattern in ("*.tif", "*.tiff"):
                    paths.extend(p for p in study.glob(pattern) if p.is_file())
    return sorted(p for p in paths if safe_path(root, p) and p.exists())


def allocated_bytes(path):
    """Count allocated space once per inode, without following symlinks."""
    seen = set()

    def size(p):
        info = p.lstat()
        inode = (info.st_dev, info.st_ino)
        if inode in seen:
            return 0
        seen.add(inode)
        return info.st_blocks * 512 if hasattr(info, "st_blocks") else info.st_size

    total = size(path)
    if path.is_dir():
        for base, dirs, files in os.walk(path, followlinks=False):
            total += sum(size(Path(base) / name) for name in dirs + files)
    return total


def has_cargo_sweep():
    """Ask Cargo, which also finds subcommands in ~/.cargo/bin when it is not on PATH."""
    try:
        result = subprocess.run(["cargo", "sweep", "--version"], capture_output=True)
    except OSError:
        return False
    return result.returncode == 0


def sweep(root, days, apply):
    """Run cargo-sweep on each workspace's target directory, a dry run unless apply."""
    if not has_cargo_sweep():
        print("cargo-sweep is not installed: cargo install cargo-sweep")
        return
    command = ["cargo", "sweep", "--time", str(days)]
    if not apply:
        command.append("--dry-run")
    for workspace in WORKSPACES:
        ws_root = root if workspace == Path(".") else root / workspace
        target = ws_root / "target"
        if not safe_path(root, target):
            print(f"Skipping cargo-sweep: {target.relative_to(root)}/ is a symlink.")
            continue
        if not target.is_dir():
            continue
        sys.stdout.flush()  # keep this script's report ahead of cargo-sweep's
        subprocess.run(command + [str(ws_root)], check=True)


def parse_worktree_list(output):
    """Parse `git worktree list --porcelain` into (path, head) pairs."""
    worktrees = []
    path = None
    head = None
    for line in output.splitlines():
        if line.startswith("worktree "):
            if path is not None:
                worktrees.append((Path(path), head))
            path = line.split(" ", 1)[1]
            head = None
        elif line.startswith("HEAD "):
            head = line.split(" ", 1)[1]
    if path is not None:
        worktrees.append((Path(path), head))
    return worktrees


def merged_claude_worktrees(root):
    """Return (removable, skipped) lists for worktrees under .claude/worktrees/."""
    common = subprocess.run(
        ["git", "-C", str(root), "rev-parse", "--path-format=absolute", "--git-common-dir"],
        capture_output=True, text=True, check=True,
    ).stdout.strip()
    main_root = Path(common).resolve().parent
    wt_parent = (main_root / ".claude/worktrees").resolve()
    current = root.resolve()
    porcelain = subprocess.run(
        ["git", "-C", str(main_root), "worktree", "list", "--porcelain"],
        capture_output=True, text=True, check=True,
    ).stdout
    removable = []
    skipped = []
    for wt_path, head in parse_worktree_list(porcelain):
        resolved = wt_path.resolve()
        if resolved == main_root or resolved == current:
            continue
        if resolved.parent != wt_parent or not resolved.is_dir():
            continue
        status = subprocess.run(
            ["git", "-C", str(resolved), "status", "--porcelain"],
            capture_output=True, text=True, check=True,
        ).stdout.strip()
        if status:
            skipped.append((resolved, "uncommitted changes"))
            continue
        if not head:
            skipped.append((resolved, "no HEAD"))
            continue
        merged = subprocess.run(
            ["git", "-C", str(main_root), "merge-base", "--is-ancestor", head, "main"],
            capture_output=True,
        )
        if merged.returncode != 0:
            skipped.append((resolved, "not merged into main"))
            continue
        removable.append(resolved)
    return main_root, sorted(removable), sorted(skipped)


def clean_worktrees(root, apply):
    """Preview or remove clean, merged worktrees under .claude/worktrees/."""
    main_root, removable, skipped = merged_claude_worktrees(root)
    total = 0
    for path in removable:
        amount = allocated_bytes(path)
        total += amount
        print(f"{amount / 2**30:8.3f} GiB  {path.relative_to(main_root)}")
    for path, reason in skipped:
        print(f"    kept      {path.relative_to(main_root)} ({reason})")
    print(f"{'Removing' if apply else 'Dry run:'} {total / 2**30:.3f} GiB in {len(removable)} merged worktrees.")
    if not removable or not apply:
        if removable:
            print("Add --apply to remove these merged worktrees.")
        return
    for path in removable:
        subprocess.run(["git", "-C", str(main_root), "worktree", "remove", str(path)], check=True)
    subprocess.run(["git", "-C", str(main_root), "worktree", "prune"], check=True)
    print("Worktree cleanup complete.")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--apply", action="store_true", help="delete the listed disposable outputs")
    parser.add_argument("--debug", action="store_true",
                        help="remove all target/debug outputs instead of just incremental caches")
    parser.add_argument("--sweep", type=int, nargs="?", const=1, metavar="DAYS",
                        help="also remove Cargo artifacts unused for DAYS days (default 1)")
    parser.add_argument("--worktrees", action="store_true",
                        help="also remove clean .claude/worktrees/* already merged into main")
    args = parser.parse_args(argv)
    clean_paths(args)
    if args.sweep is not None:
        sweep(ROOT, args.sweep, args.apply)
    if args.worktrees:
        clean_worktrees(ROOT, args.apply)


def clean_paths(args):
    paths = candidates(ROOT, args.debug)
    total = 0
    for path in paths:
        amount = allocated_bytes(path)
        total += amount
        print(f"{amount / 2**30:8.3f} GiB  {path.relative_to(ROOT)}")
    print(f"{'Removing' if args.apply else 'Dry run:'} {total / 2**30:.3f} GiB in {len(paths)} paths.")
    if not paths:
        return
    if not args.apply:
        print("Stop builds, then add --apply to delete these outputs.")
        return
    for path in paths:
        # Check again immediately before deletion; rmtree never follows child symlinks.
        if not safe_path(ROOT, path):
            raise RuntimeError(f"refusing symlinked cleanup path: {path}")
        if stat.S_ISDIR(path.lstat().st_mode):
            shutil.rmtree(path)
        else:
            path.unlink()
    print("Cleanup complete.")


if __name__ == "__main__":
    main()
