# Developer plugins (protocol v1)

Negs discovers out-of-process RAW developer plugins under the user's `plugins/`
folder (or `NEGS_PLUGINS_DIR`). Each plugin lives in its own directory with a
`plugin.json` manifest:

```json
{
  "id": "example-raw",
  "name": "Example RAW",
  "executable": "example-worker",
  "args": [],
  "extensions": ["nef", "nrw"],
  "protocol": 1
}
```

- `executable` is resolved relative to the plugin directory unless absolute.
- `extensions` are lowercased without a leading dot.
- `protocol` defaults to `1` and must match Negs' `PROTOCOL_VERSION` (`1`).

## Environment

Negs passes these environment variables when spawning a worker process:

| Variable | Meaning |
| --- | --- |
| `NEGS_PLUGIN_DIR` | Absolute path to the plugin's directory. |
| `NEGS_SCRATCH_DIR` | Per-client temporary directory owned by Negs. Place any SDK swap or scratch files here so they are removed on clean exit and crash sweeps. |

## Framing

Communication uses binary pipes (`stdin` and `stdout`). Redirect any vendor SDK
output away from `stdout` (for example, to `stderr`), which Negs captures in a
per-worker log file.

- **Requests (`stdin`)**: one UTF-8 JSON object per line (`\n`-terminated) with
  an integer `"id"` and string `"command"`. Negs sends one request in flight per
  worker at a time.
- **Replies (`stdout`)**: one UTF-8 JSON object per line (`\n`-terminated),
  optionally followed immediately by raw pixel bytes and flushed:
  - Error: `{"id": 1, "error": "message"}\n` (0 bytes follow).
  - Non-frame result (`catalog`, `reload_catalog`):
    `{"id": 1, "result": {...}}\n` (`bytes` omitted or `0`, 0 bytes follow).
  - Frame result (`render`, `thumbnail`):
    `{"id": 1, "result": {"width": W, "height": H, "channels": C, "bytes": N, ...}}\n`
    immediately followed by **exactly `N` raw pixel bytes**, flushed.

No `output_path` or `preview_path` field is sent on plugin requests, and Negs
does not read rendered pixels from disk.

### Limits and framing errors

- Maximum accepted frame payload (`MAX_FRAME_BYTES`): `1.5 GiB`
  (`256 * 1024 * 1024 * 6` bytes).
- A JSON `"error"` reply returns the error to the caller and keeps the aligned
  worker alive for subsequent requests.
- Any invalid JSON, non-integer/negative/oversized `bytes`, truncated payload,
  unexpected extra bytes after `bytes`, out-of-sequence `id`, or timeout kills
  and restarts the worker on the next request.

## Pixel layouts

- **8-bit** (`thumbnail`, 8-bit `render`):
  - Preferred: tightly packed **`RGB8`** (`"channels": 3`, `N = W * H * 3`).
  - Also accepted: tightly packed **`RGBA8`** (`"channels": 4`, `N = W * H * 4`).
- **16-bit** (`render` with `"bit_depth": 16`):
  - Tightly packed native-endian **`RGB16`** (`"channels": 3`, `N = W * H * 6`;
    4-channel `RGBA16` is also accepted by export).

Negs validates exact dimensions, channel count, and byte length before decoding.

## Commands

| Command | Purpose |
| --- | --- |
| `catalog` | Returns `{id, name, version, default_profile, profiles, controls, defaults, color_spaces}`. Each profile may include a content `revision` string (e.g. `sha256:...`). |
| `reload_catalog` | Re-scans recipes on disk and returns the updated catalog. |
| `thumbnail` | Renders a preview thumbnail (`input`, `source_generation`, `profile`, optional `profile_revision`, `params`, `long_side`, `color_space`). |
| `render` | Renders a preview or full-resolution export (`input`, `source_generation`, `profile`, optional `profile_revision`, `params`, optional `max_long_side`, optional `quality`, `bit_depth`, `color_space`). |

## Lifecycle and shutdown

- Workers are kept warm in pools per workflow (interactive preview, tray
  thumbnails, strip/grid edited thumbnails with a 20 s idle shutdown, Compare,
  and one pool per batch export thread).
- Negs caches the parsed catalog per worker process epoch and re-queries
  `catalog` only when a worker starts or restarts.
- On idle shutdown, Negs closes the worker's `stdin` and waits up to 250 ms for
  it to exit cleanly (releasing SDK handles and deleting swap files in
  `NEGS_SCRATCH_DIR`) before terminating it forcefully.
- Cancelling an in-flight export or stopping a busy worker terminates the child
  process immediately.
