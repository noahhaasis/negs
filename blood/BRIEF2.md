# Completing the Blood port

Read `W/blood/BRIEF.md` first; its rules (worktree, own package copy, correctness, tolerance, timing, report) hold, except:
- Your copy `W/blood-wip/<you>/` now starts from the finished, merged port: use its files (`render, filming, develop, grain,
  printing, scanning, spectral, gauss, optics, calib*...`). Change an existing file only where the new feature must hook
  into it, keep `check-render` etc. passing, and list each such change in your report.
- The Rust sources are `W/crates/`. They're being optimised by others in copies elsewhere; the ones in W stay as they are.
  You may add Rust example writers under `W/crates/spektrafilm-core/examples/blood_<you>.rs` that make reference inputs and outputs into
  `W/blood/refs/<you>/` (keep the total under 300 MB). Don't edit engine sources beyond `pub(crate)` or a `pub` wrapper in `src/blood_ref.rs`; say what you changed.
  Build only that example (`cargo build --release -p spektrafilm-core --example blood_<you>`); others build in the same `target`.
- Disk: ~13 GB free. Clean up temporary data you make.
- Goal of this round is *completeness*: a feature that works with every setting comes before speed. Then make it at least as fast as Rust,
  by restructuring, with SIMD, over `PoolTasks`.
- Wire the feature into `render.blood`'s `Pipeline` (settings, order of stages as in `pipeline.rs` `process_scan`/`process_convert`), so
  a whole render with it on can be compared with `Pipeline::process`, and into `calib.Setup` + `calib_sweep.blood`'s settings lines if it
  has parameters. Run a random-settings sweep of whole renders with your feature on (extend a copy of `W/blood/sweep.py` and
  `examples/blood_sweep.rs`), at least 300 cases with your own seeds, and report the numbers.
