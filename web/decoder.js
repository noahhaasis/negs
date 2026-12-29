// Decodes one photograph and ends: wasm's memory never shrinks, so a decode
// in the engine's module (web/worker.js) leaves its peak there for good. A
// phone keeps a smaller copy than it decodes; this module makes it, the
// engine takes it (`loadDecoded`) and this worker ends, which hands its
// memory back. The page starts it before it's needed, so a photograph
// doesn't wait for the module to compile.

import { lensDatabase } from "./lens-data.js";
import { threadPool } from "./pool.js";
import { isHeifBytes, decodeHeif } from "./heif.js";

// rayon's pool workers, ended with this one as web/worker.js ends them:
// Safari keeps a terminated worker waiting in `memory.atomic.wait`, and so
// the memory it shares.
const pool = threadPool();

// The page's first message says whether to start rayon; then a photograph,
// or `dispose` when the page goes away before one.
let wasm, readyMs;
async function start(threads) {
  const begun = performance.now();
  const wasm = threads ? await import("./pkg-threads/index.js") : await import("./pkg/spektrafilm_wasm.js");
  await wasm.default();
  if (threads) await pool.start(wasm, navigator.hardwareConcurrency);
  readyMs = performance.now() - begun;
  return wasm;
}

// `whiteBalance`: io.raw_white_balance as JSON, which a RAW develops at;
// `lensCorrection`: whether its lens is corrected.
// With `reference` ({ width, height, raw }: the photograph as decoded), it
// makes Prep › Match camera/original brightness's reference instead: the
// embedded camera preview for a RAW, or the file's own pixels for a JPEG,
// PNG or TIFF.
onmessage = async ({ data: { dispose, threads, bytes, maxDim, maxPixels, rawDevelop, whiteBalance, lensCorrection = false, reference } }) => {
  if (dispose) {
    pool.end(await wasm?.catch(() => null));
    return close();
  }
  if (!wasm) return void (wasm = start(threads));
  let message;
  try {
    const module = await wasm;
    const t = performance.now();
    if (reference) {
      let made;
      if (!reference.raw && isHeifBytes(bytes)) {
        const heif = await decodeHeif(bytes);
        made = module.fileReferencePredecoded(heif.pixels, heif.bitDepth, heif.width, heif.height, heif.icc ?? undefined, heif.nclx ?? undefined, reference.width, reference.height);
      } else {
        made = reference.raw
          ? module.cameraReference(bytes, reference.width, reference.height)
          : module.fileReference(bytes, reference.width, reference.height);
      }
      const pixels = made.takePixels();
      message = [{ result: { pixels, width: made.width, height: made.height, ms: performance.now() - t } }, [pixels.buffer]];
      made.free();
    } else if (isHeifBytes(bytes)) {
      const heif = await decodeHeif(bytes);
      const decoded = module.decodePredecoded(heif.pixels, heif.bitDepth, heif.width, heif.height, heif.icc ?? undefined, heif.nclx ?? undefined, maxDim, maxPixels);
      const pixels = decoded.takePixels();
      message = [{ result: { pixels, width: decoded.width, height: decoded.height, fullWidth: decoded.fullWidth, fullHeight: decoded.fullHeight,
        colour: decoded.colour, bounded: false, decodeMs: performance.now() - t, readyMs, memoryMiB: Math.round(module.memoryBytes() / 2 ** 20) } }, [pixels.buffer]];
      decoded.free();
    } else {
      // Use bounded banded Bayer develop automatically for >40 MP Bayer RAWs
      // unless ?rawDevelop=legacy is explicitly requested.
      if (lensCorrection) await lensDatabase(module, bytes);
      const decoded = rawDevelop === "bounded" || rawDevelop === "force"
        ? module.decodeBounded(bytes, maxDim, maxPixels, rawDevelop === "force", whiteBalance, lensCorrection)
        : rawDevelop === "legacy"
          ? module.decode(bytes, maxDim, maxPixels, whiteBalance, lensCorrection)
          : module.decodeAuto(bytes, maxDim, maxPixels, whiteBalance, lensCorrection);
      const pixels = decoded.takePixels();
      message = [{ result: { pixels, width: decoded.width, height: decoded.height, fullWidth: decoded.fullWidth, fullHeight: decoded.fullHeight,
        colour: decoded.colour, lens: decoded.lens, bounded: decoded.bounded, decodeMs: performance.now() - t, readyMs, memoryMiB: Math.round(module.memoryBytes() / 2 ** 20) } }, [pixels.buffer]];
      decoded.free();
    }
  } catch (e) {
    message = [{ error: String(e?.message ?? e) }];
  }
  pool.end(await wasm.catch(() => null));
  postMessage(...message);
  close();
};
