# Porting spektrafilm's CPU render path to Blood

Goal: find out whether the CPU path is faster in Blood (0.0.28) than in Rust, with
results that are *proven* to match. Correctness first, then speed.

Worktree: `/Users/noahhaasis/Projects/negs/.claude/worktrees/blood-port` (W below). Never
touch the main checkout or other worktrees. No git commits, no git stash.
`source W/blood/env.sh` puts `blood` and `cargo` on PATH.

## Learn Blood first
Read `~/.local/blood/0.0.28/share/skill/SKILL.md`, `.../skill/references/language.md`
(skim) and `.../traps.md`, and `~/.local/blood/0.0.28/share/guide/perf.md`. `blood map --sig
'std.simd.f64x4*'`, `blood show NAME` answer signature questions. Then read the shared
files here as style and idiom examples, `gauss.blood` above all.
Lessons so far: `mut` slices can't be bound to a name, only passed on, so put inner loops
in small functions taking `mut d: [f32]`; closures that capture can only be passed straight
to a call; literals need a type (`0.7f32`); write `needs { spektra.Cpu }` on whatever runs
in parallel or calls libm; integer overflow and out-of-bounds trap.

## Where you work
Your own package copy `W/blood-wip/<you>/` (so a broken file of another agent can't block
your `blood check`). It has copies of the shared files `cpu, vmath, image, gauss, refs, probe,
main.blood` and `package.blood`. Don't edit shared files except `main.blood` and `package.blood`
(ffi symbols you need, with `Libm`-style services declared in your own file); if a shared file has a bug or
needs something, fix it in your copy and say so in your report. Your code goes into new files
under your own namespaces (given in your task), because the files get merged into one
package later: every name in a namespace must be unique, `priv` ones included.

## What "correct" means
`W/blood/refs/<case>/` holds, for each of the cases `default bw slide negscan lut effects`
(420x280), the calibrated parameters and tables (`params.txt`, `*.f64`), and every stage's
input and output from the real Rust engine (`*.f32`):
`in -> film_raw -> film_log_raw -> film_pre_grain -> film_density -> print_log_raw ->
print_density -> out` (`slide` and `negscan` have no print). `W/crates/spektrafilm-core/src/blood_ref.rs`
writes them and shows exactly which Rust call makes each and which key holds which parameter.
Load with `spektra.Ref`; compare with `spektra.Diff`.

- Port the Rust arithmetic literally: same types (f32 vs f64), same order, same casts, same branches,
  same edge and NaN behaviour. Rust's `Scalar` is f32. Rust doesn't fuse multiply-adds; don't either.
- Rust's `f32::exp/powf/log10`, `f64::exp/powf/log10/sin/cos/...` are Apple's libm (`10f64.powf(x)` is compiled to
  `__exp10`). Blood's own maths functions can round differently, so add libm functions you need as a
  `shareable extern service` and use them in tables and kernels, and first of all everywhere: get each
  stage **bit-identical** (0 differ), feeding it Rust's input tap. Where Rust uses Accelerate (`vvpow`,
  `cblas_dgemm`) bit-identity isn't needed: stay within tolerance.
- Then make it fast. Per-pixel maths may move to `spektra.exp10`/`log10_pos` (<= 1 ulp in f64) or your own
  SIMD code. Tolerance for the optimised code on every case: max abs <= 1e-6 or max ulp <= 4, and never a changed
  random draw (grain, glare). If something can't meet that, say so with numbers; don't loosen it yourself.
- No approximations: no new LUTs, fewer wavelengths, or smaller kernels. Restructuring that computes the
  same thing (SIMD, loop order, fewer passes, less scratch memory, fused stages) is wanted.
- Also check edge cases your stage has (tiny images like 1x1, 5x3, 17x400; NaN/inf/negative input) by
  adding a Rust reference writer as an example next to `crates/spektrafilm-math/examples/blood_gauss.rs` where the
  taps don't cover it. A NaN or out-of-range input must do what Rust does, not trap.
- Never report a number or a pass you didn't see. If a check fails, say so.

## Speed
`W/blood/refs/big-default/` is the default case at 2400x1600. `W/target/release/examples/blood_ref time default
2400 1600 W/data 3` gives Rust's time per stage (`film_raw`, `film_raw+optics`, `develop`, `grain`, `print_expose`,
`print_develop`, `scan`). Time yours with the same input, at least 5 runs, warm, output allocated inside the
timed part, on `std.tasks.PoolTasks` threads. Always time through `W/blood/bench_lock.sh CMD...`, Rust and Blood back to
back, because other agents share the machine; keep one locked command under 60 s. `blood profile`
(see perf.md) shows where time goes. Build with `blood build spektra.main -o build/spektra` (try `--opt 3`, `--lto thin`).
CPU: M1 Pro, 8 performance cores + 2 efficiency cores.

## Report (your final message)
1. Files and public entry points. 2. A table: case x stage -> differ / max abs / max ulp, for the final optimised code.
3. Rust ms vs Blood ms per stage (median of your runs), and which restructurings beyond a literal port
the speed comes from (Rust could adopt those too, so this matters for an honest comparison).
4. Anything not ported, untested, or surprising, including Blood compiler bugs and workarounds. Keep it under 60 lines.
