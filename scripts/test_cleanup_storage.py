import io
from contextlib import redirect_stdout
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import cleanup_storage


class StorageCleanupTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / "checkout"
        self.root.mkdir()
        self.root_patch = patch.object(cleanup_storage, "ROOT", self.root)
        self.root_patch.start()
        self.addCleanup(self.root_patch.stop)
        self.disposable = [
            "target/debug/incremental/session/cache",
            "target/macos-app/verify.abc/unpacked/app",
            "target/macos-app/dmg.abc/app",
            "target/macos-app/package.abc/unpacked/app",
            "target/memory-study/before.tiff",
            "target/speed-study/after.tif",
        ]
        self.preserved = [
            "target/debug/deps/library.rlib",
            "target/release/helper",
            "target/memory-study/input.dng",
            "target/memory-study/baseline-src/main.rs",
            "target/memory-study/results.json",
            "target/speed-study/prototype.patch",
            "target/speed-study/measurements.csv",
            "target/speed-study/profile.log",
            "dist/releases/app.zip",
            ".claude/worktrees/other/target/debug/incremental/cache",
        ]
        for name in self.disposable + self.preserved:
            self.write(name)

    def write(self, name):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"artifact")
        return path

    def cleanup(self, *args):
        with redirect_stdout(io.StringIO()):
            cleanup_storage.main(list(args))

    def test_dry_run_preserves_every_file(self):
        self.cleanup()
        for name in self.disposable + self.preserved:
            self.assertTrue((self.root / name).is_file(), name)

    def test_apply_removes_only_disposable_outputs(self):
        self.cleanup("--apply")
        for name in self.disposable:
            self.assertFalse((self.root / name).exists(), name)
        for name in self.preserved:
            self.assertTrue((self.root / name).is_file(), name)

    def test_full_debug_removal_is_opt_in(self):
        self.cleanup("--apply", "--debug")
        self.assertFalse((self.root / "target/debug").exists())
        self.assertTrue((self.root / "target/release/helper").is_file())

    def test_symlinked_candidates_and_children_do_not_delete_external_files(self):
        outside = Path(self.temp.name) / "outside"
        outside.mkdir()
        source = outside / "source.tiff"
        source.write_bytes(b"keep")
        (self.root / "target/memory-study/link.tiff").symlink_to(source)
        (self.root / "target/macos-app/verify.link").symlink_to(outside, target_is_directory=True)
        (self.root / "target/macos-app/verify.abc/link").symlink_to(outside, target_is_directory=True)
        self.cleanup("--apply")
        self.assertEqual(source.read_bytes(), b"keep")
        self.assertTrue((self.root / "target/memory-study/link.tiff").is_symlink())
        self.assertTrue((self.root / "target/macos-app/verify.link").is_symlink())

    def test_symlinked_build_ancestor_is_skipped(self):
        outside = Path(self.temp.name) / "outside"
        (outside / "incremental").mkdir(parents=True)
        (outside / "incremental/cache").write_bytes(b"keep")
        link_root = Path(self.temp.name) / "linked-checkout"
        (link_root / "target").mkdir(parents=True)
        (link_root / "target/debug").symlink_to(outside, target_is_directory=True)
        self.assertEqual(cleanup_storage.candidates(link_root), [])
        self.assertEqual(cleanup_storage.candidates(link_root, debug=True), [])
        self.assertEqual((outside / "incremental/cache").read_bytes(), b"keep")

    def test_sweep_is_opt_in_and_dry_by_default(self):
        with patch.object(cleanup_storage, "has_cargo_sweep", return_value=True), \
                patch.object(cleanup_storage.subprocess, "run") as run:
            self.cleanup()
            run.assert_not_called()
            self.cleanup("--sweep")
            run.assert_called_once_with(
                ["cargo", "sweep", "--time", "1", "--dry-run", str(self.root)], check=True)

    def test_sweep_apply_uses_given_days(self):
        with patch.object(cleanup_storage, "has_cargo_sweep", return_value=True), \
                patch.object(cleanup_storage.subprocess, "run") as run:
            self.cleanup("--apply", "--sweep", "7")
            run.assert_called_once_with(
                ["cargo", "sweep", "--time", "7", str(self.root)], check=True)

    def test_sweep_without_cargo_sweep_only_prints_a_hint(self):
        with patch.object(cleanup_storage, "has_cargo_sweep", return_value=False), \
                patch.object(cleanup_storage.subprocess, "run") as run:
            self.cleanup("--apply", "--sweep")
            run.assert_not_called()

    def test_cleans_app_and_crate_workspace_incrementals_and_sweeps_each(self):
        self.write("target/release/incremental/session/cache")
        self.write("app/target/debug/incremental/session/cache")
        self.write("app/target/release/incremental/session/cache")
        self.write("app/target/release/Negs")
        self.write("crates/negs-app/target/release/incremental/session/cache")
        self.write("crates/negs-app/target/release/deps/lib.rlib")
        with patch.object(cleanup_storage, "has_cargo_sweep", return_value=True), \
                patch.object(cleanup_storage.subprocess, "run") as run:
            self.cleanup("--apply", "--sweep", "7")
        self.assertFalse((self.root / "target/release/incremental").exists())
        self.assertFalse((self.root / "app/target/debug/incremental").exists())
        self.assertFalse((self.root / "app/target/release/incremental").exists())
        self.assertFalse((self.root / "crates/negs-app/target/release/incremental").exists())
        self.assertTrue((self.root / "app/target/release/Negs").is_file())
        self.assertTrue((self.root / "crates/negs-app/target/release/deps/lib.rlib").is_file())
        swept = [call.args[0] for call in run.call_args_list]
        self.assertEqual(swept, [
            ["cargo", "sweep", "--time", "7", str(self.root)],
            ["cargo", "sweep", "--time", "7", str(self.root / "app")],
            ["cargo", "sweep", "--time", "7", str(self.root / "crates/negs-app")],
        ])

    def test_worktrees_removes_only_clean_merged_claude_worktrees(self):
        merged = self.root / ".claude/worktrees/merged-done"
        dirty = self.root / ".claude/worktrees/dirty-wip"
        unmerged = self.root / ".claude/worktrees/unmerged-branch"
        outside = self.root.parent / "manual-wt"
        for d in (merged, dirty, unmerged, outside):
            d.mkdir(parents=True)
            (d / "file").write_bytes(b"x")
        porcelain = "\n".join([
            f"worktree {self.root}",
            "HEAD 11111111",
            "branch refs/heads/main",
            "",
            f"worktree {merged}",
            "HEAD 22222222",
            "detached",
            "",
            f"worktree {dirty}",
            "HEAD 33333333",
            "detached",
            "",
            f"worktree {unmerged}",
            "HEAD 44444444",
            "branch refs/heads/unmerged-branch",
            "",
            f"worktree {outside}",
            "HEAD 22222222",
            "detached",
        ])

        class Result:
            def __init__(self, returncode=0, stdout=""):
                self.returncode = returncode
                self.stdout = stdout

        calls = []

        def fake_run(cmd, **kwargs):
            calls.append(cmd)
            if "--git-common-dir" in cmd:
                return Result(0, str(self.root / ".git") + "\n")
            if cmd[3:5] == ["worktree", "list"]:
                return Result(0, porcelain)
            if cmd[3:5] == ["status", "--porcelain"]:
                return Result(0, " M foo.rs\n" if Path(cmd[2]) == dirty.resolve() else "")
            if cmd[3:5] == ["merge-base", "--is-ancestor"]:
                return Result(0 if cmd[5] == "22222222" else 1)
            return Result(0)

        with patch.object(cleanup_storage.subprocess, "run", side_effect=fake_run):
            self.cleanup("--worktrees")
            self.assertFalse(any(cmd[3:5] == ["worktree", "remove"] for cmd in calls))
            calls.clear()
            self.cleanup("--apply", "--worktrees")

        remove_calls = [cmd for cmd in calls if cmd[3:5] == ["worktree", "remove"]]
        prune_calls = [cmd for cmd in calls if cmd[3:5] == ["worktree", "prune"]]
        self.assertEqual(remove_calls, [
            ["git", "-C", str(self.root.resolve()), "worktree", "remove", str(merged.resolve())]
        ])
        self.assertEqual(prune_calls, [
            ["git", "-C", str(self.root.resolve()), "worktree", "prune"]
        ])


if __name__ == "__main__":
    unittest.main()
