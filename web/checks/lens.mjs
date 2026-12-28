// Lens corrections in the editor, on a camera RAW without its own (such as a
// Nikon NEF), in a real page: on for a new photograph, the switch and its
// help, a change with the white balance, Reset, a preset, and a phone's tiled
// export against its preview.
//   node web/serve.mjs 8137 &
//   RAW=photo.nef node web/cdp.mjs http://localhost:8137/ web/checks/lens.mjs 3000
//   VIEW=390x844@3m RAW=photo.nef node web/cdp.mjs http://localhost:8137/ web/checks/lens.mjs 3000
export default async ({ send, evaluate }) => {
  const failures = [], log = [];
  const check = (name, ok, detail) => { log.push({ name, ok: !!ok, detail }); if (!ok) failures.push(name); };
  await evaluate(`
    globalThis.wait = (ms) => new Promise((r) => setTimeout(r, ms));
    globalThis.settle = async () => {
      for (let i = 0; i < 4000; i++) {
        await wait(50);
        const s = negs.source();
        if (s?.current && !s.busy && negs.idle() && !document.querySelector("#busy.on")) { await wait(100); if (negs.source().current && negs.idle()) return true; }
      }
      return false;
    };
    globalThis.hash = (rgba) => { let h = 2166136261; for (const v of rgba) h = Math.imul(h ^ v, 16777619); return (h >>> 0).toString(16); };
    globalThis.orig = async () => hash((await negs.readOriginal(512)).rgba);
    globalThis.row = () => [...document.querySelectorAll(".ctl")].find((r) => r.dataset.tutorialPath === "io.lens_correction.enabled");
    globalThis.lens = async () => { const s = negs.source(); return { lens: s.lens, on: s.lensOn, checked: row().querySelector("input").checked, hidden: row().hidden, orig: await orig() }; };
    globalThis.flip = async () => { row().querySelector("input").click(); await wait(300); return settle(); };
    // The export at 256 px, and how far a preview is from it.
    const createURL = URL.createObjectURL.bind(URL);
    URL.createObjectURL = (blob) => { if (blob?.type === "image/jpeg") globalThis.exported = blob; return createURL(blob); };
    const small = async (image) => { const c = new OffscreenCanvas(256, 256).getContext("2d"); c.drawImage(image, 0, 0, 256, 256); return c.getImageData(0, 0, 256, 256).data; };
    globalThis.exportSmall = async () => {
      globalThis.exported = null;
      document.getElementById("export").click();
      for (let i = 0; i < 3000 && !globalThis.exported; i++) await wait(50);
      if (!globalThis.exported) throw new Error(\`no export: \${document.getElementById("message").textContent}\`);
      const image = await createImageBitmap(globalThis.exported);
      return { width: image.width, height: image.height, rgba: await small(image) };
    };
    globalThis.previewSmall = async () => { const r = await negs.read(1024); return small(await createImageBitmap(new ImageData(new Uint8ClampedArray(r.rgba), r.width, r.height))); };
    // In green, at the same mean and spread: the brightness match differs a little.
    const level = (d) => {
      const g = Array.from({ length: d.length / 4 }, (_, i) => d[i * 4 + 1]), mean = g.reduce((a, b) => a + b) / g.length;
      const spread = Math.sqrt(g.reduce((s, v) => s + (v - mean) ** 2, 0) / g.length);
      return g.map((v) => (v - mean) / spread);
    };
    globalThis.apart = (a, b) => { const [x, y] = [level(a), level(b)]; return x.reduce((s, v, i) => s + Math.abs(v - y[i]), 0) / x.length; };
    for (let i = 0; i < 300 && !document.getElementById("engine-info").textContent.includes("·"); i++) await wait(100);
  `);
  check("no switch without a photograph", await evaluate("return row().hidden"));
  const { result: { root } } = await send("DOM.getDocument");
  const { result: { nodeId } } = await send("DOM.querySelector", { nodeId: root.nodeId, selector: "#file" });
  await send("DOM.setFileInputFiles", { nodeId, files: [process.env.RAW] });
  const on = await evaluate("await wait(1000); await settle(); return lens()");
  check("corrected when it opens", on.lens && on.on && on.checked && !on.hidden, on);
  check("the help names the lens", (await evaluate(`row().querySelector(".info").click(); await wait(200); const t = document.querySelector("[popover]:popover-open").textContent; document.querySelector("[popover]:popover-open").hidePopover(); return t`)).includes(on.lens));
  const shown = await evaluate(`
    const e = globalThis.made = await exportSmall(); await settle();
    return { width: e.width, height: e.height, same: apart(e.rgba, await previewSmall()), full: negs.fullExport().last }`);
  const off = await evaluate("await flip(); return lens()");
  check("off develops it uncorrected", !off.on && !off.checked && off.lens === on.lens && off.orig !== on.orig, off);
  const other = await evaluate("return apart(made.rgba, await previewSmall())");
  check("the export is corrected as the preview is", shown.same * 2 < other, { ...shown, other });
  const wb = await evaluate(`negs.edit("io.raw_white_balance.mode", "daylight"); await wait(300); await settle(); return lens()`);
  check("a white balance keeps the switch", !wb.on && wb.orig !== off.orig, wb);
  const reset = await evaluate(`document.getElementById("reset").click(); await wait(300); await settle(); return lens()`);
  check("Reset turns it on, and is the picture that opened", reset.on && reset.orig === on.orig, reset);
  await evaluate("await flip()");
  const preset = await evaluate(`await negs.applyPreset(JSON.stringify({ film: "kodak_gold_200", paper: "kodak_portra_endura", params: {} }), "Test"); await wait(300); await settle(); return { ...await lens(), film: negs.state().film }`);
  check("a preset keeps the switch", !preset.on && preset.film === "kodak_gold_200", preset);
  if (failures.length) throw new Error(`failed: ${failures.join("; ")}\n${JSON.stringify(log, null, 1)}`);
  return log.map((l) => `ok ${l.name}`).join("\n") + `\n${on.lens}; export ${shown.width}×${shown.height}, ${shown.same.toFixed(2)} from the corrected preview, ${other.toFixed(2)} from the bare one\n${JSON.stringify(shown.full)}`;
};
