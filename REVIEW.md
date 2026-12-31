# PR #89 Review Notes — White Balance Picker

Reviewed from branch `wb-picker` (`72c643d0`) against `origin/main`.

## Bugs & Edge Cases

### 1. Tool-switch asymmetry: pressing `W` first and then entering Crop, Heal (`H`), Burn (`B`), or Sample (`Shift+I`) leaves the WB picker in hand

The PR blocks taking the picker in hand *while* already cropping (`!self.cropping()` in `crates/negs-app/src/model/white_balance.rs:12-14` and `app/src/main.rs:2039-2045`), **but not the reverse transition**:

- **`W` → Crop / Rotate (`begin_crop`)**: `crates/negs-app/src/model.rs:2343-2353` does not clear `self.negative.pick`. Because `mouse_down` in `app/src/canvas.rs:2655-2666` checks `if this.model.negative_pick().is_some()` *before* `if this.model.cropping()`, `pick_box` remains drawn over the crop overlay and clicking a crop handle triggers a WB pick instead of dragging the handle (mapped through `shown_crop()` against the uncropped crop-session `last_image_rect`).
- **`W` → `H` / `B` (`retouch_tool`)**: `app/src/main.rs:899-910` deactivates `sampler` and opens `Pane::Retouch`, leaving `negative_pick` set. Because `Model::retouching()` requires `self.negative_pick().is_none()` (`crates/negs-app/src/model/retouch.rs:75-83`), the Retouch pane opens while the canvas keeps the WB crosshair/box active—so the user's first heal/burn stroke picks white balance instead, and pressing `H`/`B` again won't toggle Retouch off.
- **`W` → `Shift+I` (`sampler_view::toggle`)**: `app/src/sampler_view.rs:141-158` sets `app.sampler.active = true` without cancelling `negative_pick`, leaving Sample suppressed until a click consumes or cancels the WB pick.

### 2. `blown` highlight detection is tailored to `rawler`'s 3-channel Bayer clip and misses other clipped cases

In `crates/spektrafilm-io/src/white_balance.rs:450-454`:

```rust
low > 0.0 && high > 1.0 && high - low <= 1e-4 * high
```

This catches `highlights.rs`'s `clipped == 0b111` reconstruction when `max(wb_coeffs) * clip > 1.0`, where all three channels are equalized above `1.0`. However:

- **Pre-balanced / Linear DNGs (e.g. iPhone ProRAW, Lightroom lossy DNGs)**: where `AnalogBalance` makes `wb_coeffs ≈ [1, 1, 1]` and sensor clip sits at `0.97..=1.0` (`crates/spektrafilm-io/src/highlights.rs:59-80`), a 3-channel blown highlight decodes neutral at `high ≤ 1.0`, fails `high > 1.0`, and is accepted as valid `6504 K` grey.
- **macOS default decoder (`AppleRawDecoder` / `CIRAWFilter`)**: on Mac, `Auto` uses Apple RAW 9/8 with `highlightRecoveryEnabled = YES` (`crates/spektrafilm-io/src/raw/apple_raw.m:541-543`) rather than `rawler` + `highlights.rs`. Apple's highlight recovery is not guaranteed to leave blown highlights at `high > 1.0` with R/G/B within `0.01%` (`1e-4`), and `crates/spektrafilm-io/src/wb_tests.rs:821-842` only tests `RawDecoderPreference::Rawler`.
- **1- or 2-channel clipping**: if only one or two channels saturate on a bright highlight, `high - low >> 1e-4 * high`, so those reconstructed/clipped pixels are averaged into the WB patch rather than excluded.

### 3. No `Space` + drag pan while picking

`README.md:218-220` lists `W` right above *"hold Space while retouching or sampling"*, and `1×1` / `5×5` picking naturally invites zooming in and Space-panning to a small neutral target. Currently `mouse_down` in `app/src/canvas.rs:2655-2666` intercepts all presses while `negative_pick().is_some()`, with no `Space`-held pan bypass.

## Nits

### 1. Keyboard navigation on the split button

Updating `focus_shape` in `app/src/inspector.rs:657` adds the eyedropper (`Stop::Part(row_id, 0)`) to the Tab ring, though `Stop::Row(row_id)`'s focus box outlines the whole row *including* the picker button, and the averaging-area caret / `PickSizeMenu` popover has no keyboard stop or ↑/↓/Enter handling (unlike `choice_popover_key` in `app/src/focus.rs:492-520`).

### 2. Bounded preview decodes (`SPEKTRAFILM_MAX_PREVIEW_SOURCE_PIXELS`)

`WhiteBalancePick` loads with `max_pixels` (`crates/spektrafilm-native/src/main.rs:1763-1768`) and averages `size × size` pixels of `source.image`, while `pick_box_points` (`app/src/canvas.rs:1447-1460`) scales `size` by `source_size` (`source.full`). This is exact on desktop where the cap is unset, but slightly wider than `size` sensor pixels if ever exposed under a pixel cap.
