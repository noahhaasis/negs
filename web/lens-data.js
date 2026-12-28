// The lens database (data/lensfun, https://lensfun.github.io), for camera
// RAWs whose camera recorded no lens corrections. A module that decodes a RAW
// with them on (the engine, web/decoder.js, web/exporter.js) gets it first.

import { fetchFailed } from "./engine.js";

const PATH = "data/lensfun/lensfun.json";

// JPEGs and PNGs have no lens to correct. TIFFs start as many RAWs do.
const maybeRaw = (bytes) => !(bytes[0] === 0xff && bytes[1] === 0xd8) && !(bytes[0] === 0x89 && bytes[1] === 0x50);

const given = new WeakSet(); // The modules that have it.

// Gives `wasm` the database if `bytes` may need it. Without a connection a
// RAW still opens, with only its camera's own corrections; `required` (an
// export of a photograph shown with the database's) throws instead.
export async function lensDatabase(wasm, bytes, { required = false } = {}) {
  if (given.has(wasm) || !maybeRaw(bytes)) return;
  try {
    const res = await fetch(new URL(PATH, import.meta.url));
    if (!res.ok) throw fetchFailed(PATH, res);
    wasm.useLensDatabase(new Uint8Array(await res.arrayBuffer()));
    given.add(wasm);
  } catch (e) {
    if (required) throw e;
    console.warn(`No lens database: ${e.message}`);
  }
}
