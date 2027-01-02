# Bringing the Blood port's speed back to Rust

The Blood port of the CPU render (`W/blood/`) is 2.4-2.7x faster than the Rust engine with the
same results, and a trial showed the speed is the *algorithms* (SIMD-friendly loops, fused passes, less memory),
not the language: `crates/spektrafilm-core/examples/blood_kernel_back.rs`. Your job: put your
part's algorithms into the real Rust engine, for shipping, without changing results.

W = `/Users/noahhaasis/Projects/negs/.claude/worktrees/blood-port`. You work in your own copy of the
workspace, `R = W/rust-wip/<you>/` (crates, lock file, warm `target`; `data` and `blood/refs` are links). Edit only
under R, only the files your task names; other agents do the rest at the same time and all copies get merged file by
file. No git commits or stash; never touch the main checkout or other worktrees. `source W/blood/env.sh` puts cargo on PATH.
The disk has ~13 GB free: no extra target directories, no debug builds.

## Rules
- Production code: idiomatic Rust in the crate's own style, short comments saying why, no dead code left behind,
  public signatures kept unless your task says otherwise. No new dependencies, no `std::simd`, no intrinsics unless plain
  loops over `[f64; N]`/`[f32; N]` measurably fail to vectorise. No mention of Blood in the shipped code.
- Every CPU: `crates/spektrafilm-math/src/simd.rs` (read it; shared, don't edit). Kernels are `#[inline(always)]`
  bodies generic over `Madd`, wrapped with `simd_kernel!`. Never call `mul_add` directly: without the
  instruction it's a very slow library call. Where the original Rust didn't fuse, plain `a * b + c` keeps results
  bit-identical; use `Madd` only in the maths functions where the Blood code uses `fma`. No Apple-only code:
  the same kernel runs on macOS, Windows, Linux, Android (arm64) and wasm32 (one thread, `rayon` still works).
- `Scalar` is f32, or f64 with `--features precision-f64` (the parity build). Both must compile and give
  right results. Don't narrow to f32 where the f64 build doesn't.
- **What the GPU path uses must stay bit-identical**: metering (`autoexposure_ev`), calibration, colour reference,
  LUTs and anything else that computes parameters for GPU users. If you replace a function such code calls and
  the result isn't bit-identical, keep the old arithmetic for that caller.
- Per-image results: bit-identical where the Blood port's stage was (compare against `blood/refs`), else
  max abs <= 1e-6 or <= 4 ulp, never a changed random draw. NaN, infinite, negative and tiny (1x1, 17x400) inputs
  behave as before. No approximations, no smaller kernels.
- Tiled export, `pixel_scale`, dodge & burn `light`, and other arguments the Blood port left out must still work.
- Memory: don't raise the peak of a render; buffers taken and returned by value where they were.

## Checking
Keep the old implementation of each function you replace inside `#[cfg(test)]` as the reference only if it's short; otherwise
compare with the frozen references. Add focused unit tests (new kernel against the old arithmetic / libm, odd widths, edge values).
Before you finish, all of these in R:
1. `cargo run --release -p spektrafilm-core --example blood_ref -- time default 2400 1600 data 3` works, and a compare of your stages on all
   cases in `blood/refs` (`default bw slide negscan lut effects big-default`): write a small example or test that feeds
   each stage Rust's frozen input tap and reports differ / max abs / max ulp. `src/blood_ref.rs` shows the calls.
2. The crate tests of what you touched, then `cargo test --release -p spektrafilm-core -p spektrafilm-model -p spektrafilm-math -p spektrafilm-gpu`.
3. Compiles with `--features precision-f64` (`-p spektrafilm-core`), and no new clippy warnings.
4. The Intel path really runs: `cargo test --release --target x86_64-apple-darwin -p <your crate> <your tests>` runs under Rosetta.
   Do both kernels (test the `Unfused` body directly).
Never report a number or a pass you didn't see. If something fails, say so.

## Timing
`W/blood/build/blood_ref_before` is the engine before any change; same arguments. Always through `W/blood/bench_lock.sh CMD`,
old and new back to back, under 60 s per locked command; others share the machine. The target is the Blood
stage's time (`W/blood/build/spektra time-render data blood/refs/big-default 3` prints all stages). If you're more than 10%
slower, find out why.

## Report (final message, under 50 lines)
1. Files changed, and per file what changed. 2. Table case x stage -> differ / max abs / max ulp. 3. Old Rust / new Rust / Blood
ms per stage. 4. Test results per command. 5. Anything left out, uncertain or surprising.
