---
name: performance-engineering
description: How to make Negs faster (or prove it isn't worth it) - measuring renders, exports, decoding, thumbnails, memory and UI on this repo; which CPU and GPU techniques paid off here, which didn't, and how to prove the output is unchanged. Use before any speed or memory work, when something "feels slow", or when reviewing a performance claim.
---

# Performance engineering in Negs

The numbers are from an M1 Pro, October-December 2026. Treat them as a map of
where to look, and measure again before you rely on one.

## The rules

1. **Same output, by default.** Speed work keeps files byte-identical. An
   approximation is an option for Noah to decide, with the gain and the
   difference in numbers and side-by-side pictures. Approved so far:
   contact-sheet frames developed at 2000 px, and grain from one draw a layer.
2. **Time the whole job first, then its parts.** The part you were asked about
   is often not the slow one. "Use the new JPEG encoder for contact sheets"
   would have saved 0.3 s of 50: 97 % was developing the frames.
3. **Work out the most a change can gain before writing it.** Part's share x
   (1 - 1/speed-up). Under a few percent, say so and stop.
4. **Do less before doing it faster.** Rendering at the size that is needed,
   not reading twice, not rendering what is superseded: these gave 3x where
   tuning gave 10 %.
5. **Believe the app, not the prototype.** Two exports at once saved 20-33 %
   from the command line and 13 % in the app.

## 1. Measure

**The machine.** Contaminated runs came out 30-70 % slow, and other sessions
often work on this Mac.

- Check `pgrep -fl spektrafilm`, `pgrep -x rustc`, `uptime`,
  `pmset -g | grep lowpowermode`, `pmset -g batt`. GUI timings also need the
  display on: `caffeinate -d -i`.
- When several agents work at once, put every build and timing behind one lock:
  `lockf -k <lockfile> <command>`, held for at most ~3 minutes.
- Alternate old and new (ABAB). Report the range or all runs, not the best one.
- A first run pays for shader compiling, page faults and cold caches. An
  emulator once looked 60 % slower until runs alternated; it was 4 % faster.
- Byte comparisons and memory footprints stay valid on a busy machine. Timings
  don't.

**The builds.** Same profile and `MACOSX_DEPLOYMENT_TARGET` on both sides (~5 %
otherwise). `.claude/settings.json` sets a fast-building release profile; unset
`CARGO_PROFILE_RELEASE_*` for both sides to compare with shipped builds. The
old version needs its own source tree (`git worktree add --detach`): another
`--target-dir` alone just builds the new source again.

**The tools.**

| Question | Tool |
|---|---|
| One export, by step | `spektrafilm process ... --timings`; `--iters N` separates cold from warm |
| GPU time by stage | `SPEKTRAFILM_GPU_PROFILE=1`. Waits at every mark (~5 ms each), so it inflates small renders: time those whole |
| One GPU blur | `crates/spektrafilm-gpu/examples/blur_bench.rs`. Waiting on the GPU is quantised to ~1.3 ms: repeat a pass 10x a submission |
| A contact sheet, time and memory | `NEGS_SHEET_BENCH=<folder of copies> cargo test --release sheet_bench -- --nocapture` (negs-app); `NEGS_SHEET_DEVELOPERS=1` or `2` |
| Stepping through photographs | `scripts/browse_bench.py` (40 or more RAWs) |
| UI thread, strip, grid | `scripts/prerelease_bench.py`; the counting tests in `app/src/thumbs.rs` catch the known causes cheaply |
| What the last days' use cost | `sudo spindump -microstackshots` (CPU) and `-microstackshots_io` (disk): macOS samples every process and keeps about 5 days. Keep a dev build's binary, or its samples have no names |
| Disk writes | `ri_diskio_byteswritten` from `proc_pid_rusage`, a few seconds after the work |
| Memory | `/usr/bin/time -l`, `footprint -p`, `vmmap -summary`, `scripts/profile_memory.py` |

Use copies of `web/sample/*.dng` or made-up pictures, never Noah's own
photographs unasked. Count allocations, renders or requests in a test where you
can: a count doesn't depend on the machine.

## 2. Where the time goes

24 MP, one export: opening ~0.5 s (sample DNG through Apple), **~2.1 s for
Nikon NEFs through Apple RAW 9**, 3.5 s for the first in a process; GPU render
~0.7 s; JPEG ~0.05 s; process start ~0.1 s.

GPU render, 24 MP, ~29 ms/MP: halation ~185 ms, DIR couplers ~120 ms, then
grain. Halation and DIR are blurs. CPU render: ~4 s, from 13.5 s.

- A frame at 1500x1000 takes ~50 ms: fixed costs dominate, so tuning the
  per-pixel work hardly helps previews.
- Two Apple RAW 9 decodes at once each take 2-3x as long. One at a time. A
  `CIContext` also renders one image at a time.
- Per-stage details and their history: `docs/benchmarks.md`,
  `docs/performance-options-2026-10.md`
  (untracked, main checkout only).

## 3. What worked on the CPU

- **Make loops SIMD-friendly.** Most of the 13.5 -> ~4 s came from this: work on 8
  or 16 pixels at a time, in lanes, with no branches or calls inside. A port to
  another language (Blood) was at most 13 % faster than the restructured Rust;
  the data layout was the gain, not the language.
- **Write the maths functions the loop needs** (`exp10`, `log10`, `cbrt`,
  `atan2` in `spektrafilm-math/src/vmath.rs`), since library calls stop
  vectorising.
- **Choose AVX2/FMA at run time** with `simd_kernel!`
  (`spektrafilm-math/src/simd.rs`). FMA changes the last bit: compare on x86.
- **Join per-pixel passes** and work in the image's own buffer. At 24 MP a
  fresh 290 MB buffer costs as much as the arithmetic: page faults, zeroing,
  copying.
- **Blur several rows or columns at once**, not one column at a time.
- **Replace a binary search** in a hot loop with a table of buckets.
- **Look for single-threaded steps between parallel ones**: conversions,
  copies, scaling, encoding. JPEG encoding took 355-555 ms on one core and
  takes 36-53 on all.
- **A serial format can often still be split.** For JPEG: code strips side by
  side, add up their lengths, then shift the bits into place.
- **Random numbers:** a stream for every pixel, not one for the picture, lets
  CPU, GPU and tiles draw the same grain in any order.

## 4. What worked on the GPU

- **Look at the generated code** (naga's `msl::write_string`). wgpu adds work
  you didn't write:
  - workgroup memory is zeroed by one invocation; off in `build_pipeline`,
    since our shaders write before they read;
  - a volatile counter in every loop. `relaxed_loop_bounding` in
    `wgpu_backend.rs` lists the shaders without it. Only add one whose loops
    provably end, for NaN input too. For *all* shaders it changes exports.
  - new buffers are cleared at first use (~12 ms each at 24 MP), charged to
    whichever stage touches them first.
- **Copies:** uploading into a Metal buffer that wgpu doesn't zero, and copying
  with all threads, took upload from 70 to 40 ms and readback from 65 to 16.
- **Compare with the bandwidth floor:** reading and writing 290 MB takes 3.3-4.1
  ms. A pass near it is finished. A pass 5x above it is worth a look.
- **Keep the f32 stores between operations** when the bits matter. Joining two
  passes lets fast-math reorder them, and identical output on the M1 doesn't
  prove it for other GPUs.

## 5. What worked in the app

- **Render at the size that is shown**, with `Pipeline::with_pixel_scale` so the
  grain keeps the export's strength (`docs/grain-preview-scale.md`). From the
  command line: `--develop-edge`.
- **Drop superseded requests**, keep what was just developed, develop the
  neighbours ahead (`crates/negs-app/src/model/ahead.rs`).
- **Two workers, not many.** A third exporter gained nothing: they share one
  GPU and one decoder. Allow two only with 8 cores, 16 GB and no Low Power Mode
  (`sheet_rules::helpers`); a very large file goes alone.

- **Don't pass pixels through files.** On the Mac a file is written to the SSD in
  full even when it is deleted right after it was read: 98 MB a develop at
  24 MP. `spektrafilm_io::frame_buffer` is shared memory there: 0 MB, no slower
  (2027-01-02).
- **Let the system say when a folder changes** (`FolderWatch`). Listing it twice
  a second was about a tenth of the app's CPU time over five days of use.

## 6. Memory

- `MALLOC_LARGE (empty)` in `vmmap -summary` is freed memory that macOS keeps,
  not a leak. Pressure relief doesn't return it. Avoiding large temporaries does.
- An Apple decode leaves ~1.3 GB of surfaces that can be reclaimed ~8 s later.
  Don't read the footprint right after one.
- A saw-tooth in a browser tab is garbage collection. Look at the floor.
- State peak memory beside every speed-up that runs things side by side.

## 7. Prove it

- Compare files byte for byte, or pixels bit for bit, over a **sweep**: films,
  papers, slide, black and white, lab scan, negatives, odd sizes, 1-pixel
  sizes, crops, turns, tiles against whole. Bugs sit at odd widths and tile
  edges.
- To compare GPU with CPU by pixel, turn off grain **and** glare; both are
  random. Compare those by mean, RMS and spectrum. Forgetting glare once
  produced a false "GPU drift" bug.
- Keep the old way in a test as the reference (the JPEG encoder's test does).
- Check that a new test can fail: undo the fix once.
- Suspect every cache you add or meet: change each setting and see that the
  result changes. This turned up a stale lab scanner table and a stale meter.
- One machine isn't proof. List what is owed for Windows, Linux, Intel and
  Android, and what was only compile-checked. Known differences: `powi` on MSVC,
  the sign of NaN, FMA.

## 8. Tried without success

Don't repeat these without new evidence.

| Idea | Result |
|---|---|
| Rewriting the GPU's cubic lookup | No gain; its ~65 ms is mostly new memory |
| Keeping image buffers between renders | -25 ms for ~1 GB held |
| Relaxed loop bounds for all shaders | Changes exports |
| Merged Gaussians, halos at lower resolution | Declined: not exact |
| A shader for Apple only | ~3 %, declined |
| Three exports at once | No faster than two |
| JPEG stand-ins for RAW+JPEG pairs | Embedded previews already take 10-50 ms |
| `malloc_zone_pressure_relief` | No difference |
| Moving the CPU code to Blood | On hold: needs macOS 15, no Windows |

## 9. Report

Give before and after for the whole job on real sizes, the machine, the peak
memory, whether the output is identical, who benefits (GPU users? only the CPU
path? phones?) and what wasn't measured. When a prototype's promise shrinks in
the app, say so.

Add what you learned here, with the date if it is a number.
