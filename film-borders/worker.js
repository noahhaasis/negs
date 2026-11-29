// The border engine (crates/negs-borders-wasm) off the page's thread. The
// page keeps one for previews and starts one per Save, so the memory of a
// batch of full-size photos goes when it's done.
import init, * as wasm from "./pkg/negs_borders_wasm.js";

const MATERIAL = ["borders/film.png", "borders/35mm/material.png"];

const ready = (async () => {
  await init();
  await Promise.all(MATERIAL.map(async (path) => {
    const res = await fetch(new URL(`data/${path}`, import.meta.url));
    if (!res.ok) throw new Error(`Couldn't load ${path} (${res.status})`);
    wasm.registerData(path, new Uint8Array(await res.arrayBuffer()));
  }));
})();

function image(img) {
  try {
    return { width: img.width, height: img.height, bytes: img.takeBytes() };
  } finally {
    img.free();
  }
}

const ops = {
  stocks: () => JSON.parse(wasm.stocks()),
  size: ({ w, h, settings }) => [...wasm.outputSize(w, h, settings)],
  preview: ({ rgba, w, h, settings, frame }) => image(wasm.preview(rgba, w, h, settings, frame)),
  export: ({ bytes, settings, frame, edit }) => image(wasm.exportJpeg(bytes, settings, frame, edit ?? "")),
};

onmessage = async ({ data: { id, op, args } }) => {
  try {
    await ready;
    const result = ops[op](args);
    postMessage({ id, result }, result?.bytes ? [result.bytes.buffer] : []);
  } catch (e) {
    postMessage({ id, error: String(e?.message ?? e) });
  }
};
