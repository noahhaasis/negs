// node --test web/checks/brightness-match.test.mjs (after bash web/build.sh)
// Checks non-RAW (JPEG/PNG/TIFF) and RAW brightness-reference extraction and
// exposure placement through the compiled WASM module.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { deflateSync } from "node:zlib";
import { PREP_SECTIONS } from "../controls.js";

const web = join(dirname(fileURLToPath(import.meta.url)), "..");
const root = join(web, "..");
const dataDir = join(root, "data");
const wasm = await import("../pkg/spektrafilm_wasm.js");
await wasm.default({ module_or_path: readFileSync(join(web, "pkg/spektrafilm_wasm_bg.wasm")) });

// Minimal PNG encoder (RGB8 or RGBA8, optional extra chunks before IDAT).
const crcTable = new Uint32Array(256);
for (let i = 0; i < 256; i++) {
  let c = i;
  for (let k = 0; k < 8; k++) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
  crcTable[i] = c >>> 0;
}
function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) c = crcTable[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}
function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const tag = Buffer.from(type, "ascii");
  const body = Buffer.concat([tag, data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body), 0);
  return Buffer.concat([len, body, crc]);
}
function makePng(width, height, { alpha = false, pixel, extraChunks = [] } = {}) {
  const bpp = alpha ? 4 : 3;
  const raw = Buffer.alloc((1 + width * bpp) * height);
  for (let y = 0; y < height; y++) {
    const row = y * (1 + width * bpp);
    raw[row] = 0;
    for (let x = 0; x < width; x++) {
      const p = pixel(x, y);
      for (let c = 0; c < bpp; c++) raw[row + 1 + x * bpp + c] = p[c];
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = alpha ? 6 : 2;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    pngChunk("IHDR", ihdr),
    ...extraChunks,
    pngChunk("IDAT", deflateSync(raw)),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

// Minimal uncompressed little-endian TIFF (RGB8 or RGB32F).
function makeTiff(width, height, { float = false, pixel } = {}) {
  const samples = 3;
  const bps = float ? 32 : 8;
  const sampleFormat = float ? 3 : 1;
  const stripSize = width * height * samples * (bps / 8);
  const entries = [
    [256, 4, 1, width],
    [257, 4, 1, height],
    [258, 3, 3, 0], // BitsPerSample offset filled below
    [259, 3, 1, 1], // Uncompressed
    [262, 3, 1, 2], // RGB
    [273, 4, 1, 0], // StripOffsets filled below
    [277, 3, 1, samples],
    [278, 4, 1, height],
    [279, 4, 1, stripSize],
    [284, 3, 1, 1], // Chunky
    [339, 3, 3, 0], // SampleFormat offset filled below
  ];
  const ifdAt = 8;
  const ifdSize = 2 + entries.length * 12 + 4;
  const bpsAt = ifdAt + ifdSize;
  const sfAt = bpsAt + 6;
  const dataAt = sfAt + 6;
  const buf = Buffer.alloc(dataAt + stripSize);
  buf.write("II", 0, "ascii");
  buf.writeUInt16LE(42, 2);
  buf.writeUInt32LE(ifdAt, 4);
  buf.writeUInt16LE(entries.length, ifdAt);
  entries.forEach(([tag, type, count, val], i) => {
    const at = ifdAt + 2 + i * 12;
    buf.writeUInt16LE(tag, at);
    buf.writeUInt16LE(type, at + 2);
    buf.writeUInt32LE(count, at + 4);
    const value = tag === 258 ? bpsAt : tag === 339 ? sfAt : tag === 273 ? dataAt : val;
    if (type === 3 && count === 1) buf.writeUInt16LE(value, at + 8);
    else buf.writeUInt32LE(value, at + 8);
  });
  for (let c = 0; c < 3; c++) {
    buf.writeUInt16LE(bps, bpsAt + c * 2);
    buf.writeUInt16LE(sampleFormat, sfAt + c * 2);
  }
  let pos = dataAt;
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const p = pixel(x, y);
      for (let c = 0; c < 3; c++) {
        if (float) { buf.writeFloatLE(p[c], pos); pos += 4; }
        else buf[pos++] = p[c];
      }
    }
  }
  return buf;
}

async function renderLoaded(engine, film, paper, maxDim = 256) {
  for (;;) {
    const r = await engine.render(film, paper, "", maxDim, false, false);
    const missing = r.missing;
    r.free();
    if (!missing.length) return;
    for (const path of missing) wasm.registerData(path, readFileSync(join(dataDir, path)));
  }
}

test("Prep match control defines RAW and non-RAW labels and tooltips", () => {
  const brightness = PREP_SECTIONS.find((s) => s.title === "Brightness");
  const match = brightness.controls.find((c) => c.kind === "match");
  assert.equal(match.label, "Match camera brightness");
  assert.equal(match.fileLabel, "Match original brightness");
  assert.ok(match.help.includes("camera’s own preview"));
  assert.ok(match.fileHelp.includes("file itself"));
});

test("fileReference bounds dimensions, honours orientation, and rejects alpha, float, mismatch, and DNG", () => {
  // Large opaque PNG is reduced to LONG_SIDE (512) while keeping aspect.
  const large = makePng(1024, 512, { pixel: () => [128, 128, 128] });
  const ref = wasm.fileReference(large, 1024, 512);
  try {
    assert.equal(ref.width, 512);
    assert.equal(ref.height, 256);
    const pixels = ref.takePixels();
    assert.equal(pixels.length, 512 * 256 * 3);
    // sRGB 128/255 ≈ 0.21586 linear.
    assert.ok(Math.abs(pixels[0] - 0.21586) < 0.005, `unexpected linear value: ${pixels[0]}`);
  } finally { ref.free(); }

  // Mismatched orientation is refused as photograph-scoped UNUSABLE.
  assert.throws(() => wasm.fileReference(large, 512, 1024), /UNUSABLE: The photograph’s orientation couldn’t be matched\./);

  // Transparent PNG is refused.
  const alpha = makePng(16, 16, { alpha: true, pixel: () => [128, 128, 128, 255] });
  assert.throws(() => wasm.fileReference(alpha, 16, 16), /UNUSABLE: Transparent images can’t be matched\./);

  // Floating-point TIFF is refused.
  const floatTiff = makeTiff(16, 16, { float: true, pixel: () => [0.18, 0.18, 0.18] });
  assert.throws(() => wasm.fileReference(floatTiff, 16, 16), /UNUSABLE: Floating-point images can’t be matched\./);

  // Opaque integer TIFF succeeds.
  const rgbTiff = makeTiff(32, 24, { pixel: (x, y) => [40 + x * 4, 60 + y * 5, 140] });
  const tiffRef = wasm.fileReference(rgbTiff, 32, 24);
  try {
    assert.equal(tiffRef.width, 32);
    assert.equal(tiffRef.height, 24);
    assert.equal(tiffRef.takePixels().length, 32 * 24 * 3);
  } finally { tiffRef.free(); }

  // EXIF orientation 6 (90 deg CW) in PNG eXIf chunk rotates to portrait.
  const exif = Buffer.from("II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0", "latin1");
  const oriented = makePng(8, 4, {
    pixel: (x, y) => [x * 30, y * 60, 120],
    extraChunks: [pngChunk("eXIf", exif)],
  });
  const orientedRef = wasm.fileReference(oriented, 4, 8);
  try {
    assert.equal(orientedRef.width, 4);
    assert.equal(orientedRef.height, 8);
  } finally { orientedRef.free(); }

  // DNG is refused by fileReference (RAWs use cameraReference).
  const dng = readFileSync(join(web, "sample/DSC_6377.dng"));
  assert.throws(() => wasm.fileReference(dng, 1500, 1000), /UNUSABLE: The photograph couldn’t be read for matching\./);
});

test("placeExposure matches both a JPEG (via fileReference) and a RAW (via cameraReference)", async () => {
  const engine = wasm.Engine.newCpu();
  try {
    // 1. Non-RAW JPEG: docs/card.jpg
    const jpeg = readFileSync(join(root, "docs/card.jpg"));
    const [, , jw, jh] = [...engine.load(jpeg, 0, 0)];
    assert.notEqual(JSON.parse(engine.inputColour()).source, "raw");
    await renderLoaded(engine, "kodak_portra_400", "kodak_portra_endura");
    const jRef = wasm.fileReference(jpeg, jw, jh);
    let jPixels, jrw, jrh;
    try {
      jPixels = jRef.takePixels();
      jrw = jRef.width;
      jrh = jRef.height;
    } finally { jRef.free(); }
    assert.ok(Math.max(jrw, jrh) <= 512 && jrw >= 2 && jrh >= 2);
    const jPlacement = JSON.parse(await engine.placeExposure("kodak_portra_400", "kodak_portra_endura", "", jPixels, jrw, jrh));
    assert.ok(Number.isFinite(jPlacement.exposure_ev) && Math.abs(jPlacement.exposure_ev) <= 3,
      `unexpected JPEG placement: ${JSON.stringify(jPlacement)}`);

    // 2. Synthetic darker vs brighter opaque PNGs produce meaningfully different EVs.
    const gradient = (offset) => makePng(128, 96, {
      pixel: (x, y) => {
        const v = Math.max(8, Math.min(245, Math.round(offset + (x / 127) * 90 + (y / 95) * 40)));
        return [v, Math.max(8, v - 6), Math.min(245, v + 4)];
      },
    });
    const darkPng = gradient(35);
    const brightPng = gradient(110);
    const solvePng = async (bytes) => {
      const [, , w, h] = [...engine.load(bytes, 0, 0)];
      await renderLoaded(engine, "kodak_portra_400", "kodak_portra_endura");
      const r = wasm.fileReference(bytes, w, h);
      let px, rw, rh;
      try { px = r.takePixels(); rw = r.width; rh = r.height; } finally { r.free(); }
      return JSON.parse(await engine.placeExposure("kodak_portra_400", "kodak_portra_endura", "", px, rw, rh));
    };
    const darkPlace = await solvePng(darkPng);
    const brightPlace = await solvePng(brightPng);
    assert.ok(Number.isFinite(darkPlace.exposure_ev) && Number.isFinite(brightPlace.exposure_ev));
    assert.ok(brightPlace.exposure_ev > darkPlace.exposure_ev + 0.3,
      `bright PNG (${brightPlace.exposure_ev}) should place brighter than dark PNG (${darkPlace.exposure_ev})`);

    // 3. RAW DNG: web/sample/DSC_6377.dng continues using cameraReference.
    const dng = readFileSync(join(web, "sample/DSC_6377.dng"));
    const [, , rw, rh] = [...engine.load(dng, 0, 0)];
    assert.equal(JSON.parse(engine.inputColour()).source, "raw");
    await renderLoaded(engine, "kodak_portra_400", "kodak_portra_endura");
    const rRef = wasm.cameraReference(dng, rw, rh);
    let rPixels, rrw, rrh;
    try {
      rPixels = rRef.takePixels();
      rrw = rRef.width;
      rrh = rRef.height;
    } finally { rRef.free(); }
    const rPlacement = JSON.parse(await engine.placeExposure("kodak_portra_400", "kodak_portra_endura", "", rPixels, rrw, rrh));
    assert.ok(Number.isFinite(rPlacement.exposure_ev) && Math.abs(rPlacement.exposure_ev) <= 3,
      `unexpected RAW placement: ${JSON.stringify(rPlacement)}`);
  } finally {
    engine.free();
  }
});
