# Building

Claude sessions build `--release` without LTO, with 16 codegen units and
incremental compilation (`.claude/settings.json`). Renders are byte-identical
to the shipping profile and within 1% as fast, and rebuilds are ~10× faster.
CI and `web/build.sh` keep `Cargo.toml`'s shipping profile. To compare speed
against shipped builds or older numbers, unset the `CARGO_PROFILE_RELEASE_*`
variables for both sides.

- Try the macOS app: `scripts/package_macos_app.sh --dev` gives
  `dist/negs-macos-dev/Negs.app`: the GPUI app (`app/`) built in
  `app/target`, the engine in `target/release`, and Sparkle (fetched once by
  `scripts/fetch_sparkle.sh`). For UI work that doesn't need release speed,
  use `--dev --debug`. Run the script without `--dev` (universal, DMG,
  source archive) only when packaging is the task. It replaces
  `dist/negs-macos`, which may be the app Noah is running. The SwiftUI app
  that `macos/` held is retired; it is in git history before its removal.
- GPUI app tests: `cargo test --release --manifest-path app/Cargo.toml`
  (`-p negs-app` for the shared model, `-p negs-sheet` for contact sheets).
  Avoid running Cargo directly on `crates/negs-app/Cargo.toml` or
  `crates/negs-sheet/Cargo.toml`: both are standalone workspaces and compile
  separate multi-GB `target/` directories instead of reusing `app/target`.
- Rust tests: run the crate or test you touched
  (`cargo test --release -p spektrafilm-core --test prep`) before the whole
  workspace (`cargo test --release --workspace --exclude spektrafilm-wasm`).
- New worktrees get a copy-on-write clone of the main checkout's
  `target/{release,debug}` and `app/target/{release,debug}` from a
  post-checkout hook
  (`scripts/seed_worktree_build.sh --install`), so only the workspace crates
  build. Don't point a worktree's `--target-dir` at the main checkout: shared
  build directories serialise sessions and rebuild each other's crates.
- **Worktree & build storage hygiene:** Each worktree accumulates 20–30 GB of
  Rust build outputs once compiled. Remove a worktree under
  `.claude/worktrees/<name>` (`git worktree remove <path>`) as soon as its
  branch is merged or abandoned. To reclaim stale incremental caches, Cargo
  artifacts, and merged `.claude/worktrees/*` safely in one step, run
  `python3 scripts/cleanup_storage.py --apply --sweep 7 --worktrees` (omit
  `--apply` for a dry run).

# Windows PC

All Windows work happens in `C:\Users\Noah\Projects\negs`, which stays on
main. `C:\Users\Noah\.negs\build-main.cmd` pulls GitHub's main and builds it:
the app is `C:\Users\Noah\Projects\negs\app\target\release\Negs.exe`. A
branch gets a worktree under `negs\worktrees\<name>` with
`C:\Users\Noah\.negs\wt.cmd <name> <mac-branch> [build]`; remove it when done.
Don't clone the repo into `.negs` or make other `Projects\negs-*` folders.

# Before a release

After large changes to the GPUI app's strip, grid, thumbnails or UI-thread
scheduling, run `scripts/prerelease_bench.py run --app <Negs> --machine mac`
and `scripts/prerelease_bench.py pc --exe <Negs.exe>` (issue #24: a large
folder kept the UI thread busy). Not in the development loop: the counting
tests in `app/src/thumbs.rs` cover the known causes cheaply.
