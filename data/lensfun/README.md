# Lens database

`lensfun.json` holds the measured distortion, lateral chromatic aberration and
vignetting of about 1,600 lenses, from the [Lensfun](https://lensfun.github.io)
project's database (commit
[4305b300](https://github.com/lensfun/lensfun/commit/4305b30012fc9fff7fe167dafd140116837be698),
2026-12-21). Negs uses it for camera RAWs that carry no corrections of their
own (`docs/lens-corrections-plan.md`).

**Licence:** Creative Commons Attribution-ShareAlike 3.0 ([LICENSE.txt](LICENSE.txt)),
by the Lensfun contributors. Only the database is under it; Negs's
reader (`crates/spektrafilm-io/src/lens/database.rs`) is its own code, and
Lensfun's library is not part of Negs.

**Changes:** `scripts/lensfun_data.py` converts Lensfun's XML files to one JSON
file. The mounts, cameras, lens names and calibration numbers stay as they are.
Left out is what Negs doesn't read: translated names, lenses without a
calibration, generic lenses, crops, fields of view and real focal lengths. A changed copy of
this file has to stay under the same licence.
