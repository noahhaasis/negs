import { applyRgba } from "./crop.js";
import { lensDatabase } from "./lens-data.js";

// The engine inside the worker (web/worker.js): fetch whatever data files a
// render asks for, then retry.
export function client(wasm, kind) {
  let engine;
  return {
    async start() {
      engine = kind === "gpu" ? await wasm.Engine.newGpu() : wasm.Engine.newCpu();
    },
    backend: () => engine.backend(),
    setDiffusionGridBudget: (bytes) => engine.setDiffusionGridBudget(bytes),
    releaseRenderBuffers: () => engine.releaseRenderBuffers(),
    autoexposureEv: (film, params) => engine.autoexposureEv(film, params),
    // An OffscreenCanvas the WebGPU engine presents renders on.
    setCanvas: (canvas) => engine.setCanvas(canvas),
    // Where that canvas shows the photograph, drawn again at once without
    // the film chain; and where it drew the last frame.
    show: (width, height, rect, background, original = false, border = [], transform = [], vignette = []) =>
      engine.show(width, height, rect, background, original, border, transform, vignette),
    finishPhoto: (rgba, width, height, crop, rotation, vignette = []) => {
      const out = applyRgba(rgba, width, height, crop, rotation);
      if (vignette.length === 4 && Math.abs(vignette[0]) > 1e-6) {
        out.rgba = wasm.applyVignette(out.rgba, out.width, out.height, vignette);
      }
      return out;
    },
    // A border texture's PNG at its data path, kept for exports, and on the
    // canvas for views whose border has one.
    borderTexture(path, bytes) {
      wasm.registerData(path, bytes);
      return [...engine.borderTexture(path)];
    },
    // A procedural 120 film border mask uploaded to the GPU canvas (and
    // returned as RGBA bytes when the 2D canvas fallback needs a bitmap).
    filmBorderTexture(width, height, seed, returnBytes = false) {
      const rgba = engine.filmBorderTexture(width, height, seed, returnBytes);
      return { width, height, rgba: returnBytes ? rgba : null };
    },
    // A border around an export's bytes, as the CLI adds one.
    async addBorder(rgba, width, height, style, options, instagram, film) {
      return dataResult(wasm, () => wasm.addBorder(rgba, width, height, style, options, instagram, film), (r) =>
        ({ width: r.width, height: r.height, rgba: r.rgba, elapsedMs: r.elapsedMs, memoryMiB: Math.round(wasm.memoryBytes() / 2 ** 20) }));
    },
    shownRect: () => [...engine.shownRect()],
    // The largest frame the WebGPU engine renders and shows.
    limits: () => [...engine.limits()],
    // `width` × `height` as decoded; the engine keeps `kept` × `keptHeight`,
    // within `maxDim` and `maxPixels` (0: no limit). A RAW develops at
    // `whiteBalance` (io.raw_white_balance as JSON; omitted: As Shot);
    // `colour` is what the loader read the photograph as (InputColour JSON).
    // `lensCorrection` corrects a RAW's lens; `lens` is what can: undefined,
    // "" (its camera's data), or the lens the database's corrections are for.
    async load(bytes, maxDim, maxPixels = 0, whiteBalance, lensCorrection = false) {
      if (lensCorrection) await lensDatabase(wasm, bytes);
      const t = performance.now();
      engine.forget();
      const [kept, keptHeight, width, height] = engine.load(bytes, maxDim, maxPixels, whiteBalance, lensCorrection);
      return { width, height, kept, keptHeight, colour: engine.inputColour(), lens: engine.lens, decodeMs: performance.now() - t };
    },
    // A photograph web/decoder.js decoded, as `load` keeps one. The last
    // goes before its pixels are copied in, which then take its room.
    loadDecoded({ pixels, width, height, fullWidth, fullHeight, colour, lens }) {
      engine.forget();
      engine.loadDecoded(pixels, width, height, colour);
      return { width: fullWidth, height: fullHeight, kept: width, keptHeight: height, colour, lens };
    },
    // Prep › Match camera brightness (app.js): the engine's placement of
    // the loaded photograph against `reference` (linear sRGB, from
    // web/decoder.js), as JSON; and the note for a reason it failed with.
    placeExposure: (film, paper, params, reference, width, height) => engine.placeExposure(film, paper, params, reference, width, height),
    brightnessFailure: (reason) => [...wasm.brightnessFailure(reason)],
    // A film or paper preview (app.js): the loaded photograph through these
    // stocks, its frame within `longSide`, then cropped and turned as an
    // export is. The engine keeps up to `pipelines` stocks calibrated.
    async thumbnail(film, paper, params, longSide, pipelines, crop, rotation) {
      const r = await dataResult(wasm, () => engine.thumbnail(film, paper, params, longSide, pipelines), (r) =>
        ({ width: r.width, height: r.height, rgba: r.rgba, backend: r.backend, elapsedMs: r.elapsedMs, stages: r.stages }));
      return { ...r, ...applyRgba(r.rgba, r.width, r.height, crop, rotation), memoryMiB: Math.round(wasm.memoryBytes() / 2 ** 20) };
    },
    releaseThumbnails: () => engine.releaseThumbnails(),
    // `exportSide`: the longer side of this edit's export, whose grain a
    // smaller frame then shows at its size.
    async render(film, paper, params, maxDim, interactive, present = false, exportSide) {
      return dataResult(wasm, () => engine.render(film, paper, params, maxDim, interactive, present, exportSide), (r) =>
        ({ width: r.width, height: r.height, rgba: r.rgba, presented: r.presented, backend: r.backend, elapsedMs: r.elapsedMs, stages: r.stages,
          memoryMiB: Math.round(wasm.memoryBytes() / 2 ** 20) }));
    },
    // Unquantised scan for golden tests; normal renders keep their byte-only
    // readback/presentation path. Free the wasm wrapper after copying its fields.
    async renderRaw(film, paper, params, maxDim) {
      return dataResult(wasm, () => engine.renderRaw(film, paper, params, maxDim), (r) =>
        ({ width: r.width, height: r.height, scan: r.scan, rgba: r.rgba, backend: r.backend, stages: r.stages }));
    },
    // The photograph before any film, kept on the canvas to show in the
    // developed frame's place when `present`; otherwise its bytes.
    original(params, maxDim, present = false) {
      const r = engine.original(params, maxDim, present);
      try {
        return { width: r.width, height: r.height, rgba: r.rgba, presented: r.presented, elapsedMs: r.elapsedMs, stages: r.stages };
      } finally { r.free(); }
    },
    // A preset file applied to `current` params on the edit's `film` and
    // `paper` (crates/spektrafilm-wasm importPreset): { film, paper, params,
    // border, includes, takes } with params, border and includes as JSON
    // (border and includes unset where the file has none) and the params
    // paths it overwrites, or the reason it can't.
    importPreset: (text, current, film, paper) => preset(wasm, () => wasm.importPreset(text, current, film, paper),
      (r) => ({ film: r.film, paper: r.paper, params: r.text, border: r.border, includes: r.includes, takes: r.takes })),
    // The edit as a desktop-compatible preset file's text: all its settings,
    // or those of `selection` (web/preset-edits.js selectionOf, as JSON),
    // with `border` (the file's form, as JSON) if given.
    exportPreset: (film, paper, params, selection, border) => preset(wasm,
      () => wasm.exportPreset(film, paper, params, selection, border), (r) => r.text),
    // The edit's film/paper look as a `size`³ CUBE file's text (desktop's
    // Export LUT).
    exportLut: (film, paper, params, size) => preset(wasm, () => wasm.exportLut(film, paper, params, size), (r) => r.text),
    // The M/Y shifts that print a mid-grey neutral (Balance Print).
    async balancePrint(film, paper, params) {
      return dataResult(wasm, () => wasm.balancePrint(film, paper, params), (r) =>
        ({ m: r.mFilterShift, y: r.yFilterShift, elapsedMs: r.elapsedMs }));
    },
  };
}

// wasm-bindgen's getters copy Vecs into JS; the Rust result still owns the
// originals. Free it before the next render/fetch instead of waiting for GC
// in a busy worker (an export alone can otherwise retain another RGBA image).
async function dataResult(wasm, call, read) {
  for (;;) {
    const r = await call();
    let missing, value;
    try {
      missing = r.missing;
      if (!missing.length) value = read(r);
    } finally { r.free(); }
    if (!missing.length) return value;
    await fetchData(wasm, missing);
  }
}

// A preset call, after fetching the stock profiles it asks for. A profile
// that doesn't exist (404) is an unknown stock: the call's own reason.
async function preset(wasm, call, result) {
  for (;;) {
    const r = call();
    let missing, error, value;
    try {
      ({ missing, error } = r);
      value = error ? null : result(r);
    } finally { r.free(); }
    if (missing.length) {
      try {
        await fetchData(wasm, missing);
      } catch (e) {
        if (e.status === 404 && error) throw new Error(error);
        throw e;
      }
      continue;
    }
    if (error) throw new Error(error);
    return value;
  }
}

async function fetchData(wasm, paths) {
  await Promise.all(paths.map(async (path) => {
    // Beside this file, not the origin root: the app may be served under a
    // path (getnegs.com/try/).
    const res = await fetch(new URL(`data/${path}`, import.meta.url));
    if (!res.ok) throw fetchFailed(path, res);
    wasm.registerData(path, new Uint8Array(await res.arrayBuffer()));
  }));
}

// Why a file didn't arrive: the service worker (web/sw.js) says when it's
// offline and the file isn't saved, or when a newer Negs replaced it.
export function fetchFailed(path, res) {
  const why = res.headers.get("X-Negs-Offline");
  const message = why === "updated" ? `${path} has changed in a newer Negs; reload to use it`
    : why ? `${path} isn't saved for offline use; connect to the internet to download it`
    : `${path}: ${res.status}`;
  return Object.assign(new Error(message), { status: res.status, offline: !!why });
}
