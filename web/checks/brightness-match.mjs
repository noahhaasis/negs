// node web/cdp.mjs http://localhost:8137/ web/checks/brightness-match.mjs 3000
// End-to-end browser check for Prep › Match original / camera brightness on
// non-RAW (JPEG, transparent PNG) and RAW (DNG) photographs.
export default async ({ evaluate }) => {
  const check = (ok, message) => { if (!ok) throw new Error(message); };
  await evaluate(`
    globalThis.wait = (ms) => new Promise((r) => setTimeout(r, ms));
    globalThis.until = async (test, label = "condition") => {
      for (let i = 0; i < 2400; i++) { if (test()) return; await wait(25); }
      throw new Error("Timed out waiting for " + label + ": " + JSON.stringify(negs.match()));
    };
    await until(() => !!globalThis.negs, "negs");
    // Wait for engine startup.
    await wait(200);
  `);

  // 1. Opaque JPEG: Match original brightness runs automatically, hides meter,
  //    re-solves on stock change, toggles cleanly.
  const jpeg = await evaluate(`
    const c = new OffscreenCanvas(320, 214);
    const ctx = c.getContext("2d");
    const grad = ctx.createLinearGradient(0, 0, 320, 214);
    grad.addColorStop(0, "#1e242c");
    grad.addColorStop(0.5, "#8a7c6e");
    grad.addColorStop(1, "#e6ddd2");
    ctx.fillStyle = grad;
    ctx.fillRect(0, 0, 320, 214);
    const url = URL.createObjectURL(await c.convertToBlob({ type: "image/jpeg", quality: 0.95 }));
    try { await negs.open(url); } finally { URL.revokeObjectURL(url); }
    await until(() => negs.match().match?.ev != null && !negs.match().solving && negs.idle(), "JPEG match");
    negs.pane("prep");
    await wait(50);
    const matchRow = document.querySelector("[data-tutorial-path=match]");
    const label = matchRow.querySelector("label > span").textContent;
    matchRow.querySelector(".info").click();
    const tip = document.getElementById("tip").textContent;
    matchRow.querySelector(".info").click();
    const meterHidden = document.querySelector('[data-tutorial-path="camera.auto_exposure"]').hidden;
    const first = negs.match();

    // Change film: re-solves for the new stock.
    const film = document.getElementById("film");
    const other = [...film.options].find((o) => o.value !== negs.state().film && /Tri-X|Gold|Velvia|Ektar/i.test(o.textContent));
    film.value = other.value;
    film.dispatchEvent(new Event("change"));
    await until(() => !negs.match().pending && !negs.match().solving && negs.idle(), "JPEG film change re-match");
    const afterFilm = negs.match();

    // Toggle off: brightness stays in prep.exposure_ev, meter reappears.
    negs.setMatch(false);
    await until(() => negs.idle(), "JPEG match off");
    const off = negs.match();
    const meterShownOff = !document.querySelector('[data-tutorial-path="camera.auto_exposure"]').hidden;

    // Toggle back on: re-matches.
    negs.setMatch(true);
    await until(() => negs.match().match?.ev != null && !negs.match().solving && negs.idle(), "JPEG match back on");
    const backOn = negs.match();
    return { raw: negs.source().raw, hidden: matchRow.hidden, label, tip, meterHidden, first, afterFilm, off, meterShownOff, backOn };
  `);
  check(!jpeg.raw, "JPEG classified as RAW");
  check(!jpeg.hidden, "Match row hidden for JPEG");
  check(jpeg.label === "Match original brightness", `Unexpected JPEG label: ${jpeg.label}`);
  check(jpeg.tip.includes("about as bright as the file itself"), `Unexpected JPEG tooltip: ${jpeg.tip}`);
  check(jpeg.meterHidden, "Meter not hidden while JPEG match active");
  check(jpeg.first.active && Number.isFinite(jpeg.first.match.ev), `JPEG match failed: ${JSON.stringify(jpeg.first)}`);
  check(jpeg.first.note.includes("to match the original"), `Unexpected JPEG note: ${jpeg.first.note}`);
  check(jpeg.afterFilm.active && Number.isFinite(jpeg.afterFilm.match.ev), `JPEG re-match failed: ${JSON.stringify(jpeg.afterFilm)}`);
  check(!jpeg.off.active && Math.abs(jpeg.off.exposure - jpeg.afterFilm.exposure) < 1e-6 && jpeg.meterShownOff,
    `JPEG match off did not preserve brightness / show meter: ${JSON.stringify(jpeg.off)}`);
  check(jpeg.backOn.active && Number.isFinite(jpeg.backOn.match.ev), `JPEG match back on failed: ${JSON.stringify(jpeg.backOn)}`);

  // 2. Transparent PNG: refused clearly, meter stays visible.
  const png = await evaluate(`
    const c = new OffscreenCanvas(120, 80);
    const ctx = c.getContext("2d");
    ctx.fillStyle = "#887766";
    ctx.fillRect(0, 0, 120, 80);
    const url = URL.createObjectURL(await c.convertToBlob({ type: "image/png" }));
    try { await negs.open(url); } finally { URL.revokeObjectURL(url); }
    await until(() => negs.match().failure != null && !negs.match().solving && negs.idle(), "transparent PNG refusal");
    const matchRow = document.querySelector("[data-tutorial-path=match]");
    return {
      raw: negs.source().raw,
      label: matchRow.querySelector("label > span").textContent,
      meterShown: !document.querySelector('[data-tutorial-path="camera.auto_exposure"]').hidden,
      match: negs.match(),
    };
  `);
  check(!png.raw && png.label === "Match original brightness", `Unexpected PNG state: ${JSON.stringify(png)}`);
  check(!png.match.active && png.match.failure === "Transparent images can’t be matched." && png.match.note === "Transparent images can’t be matched.",
    `Unexpected transparent PNG failure: ${JSON.stringify(png.match)}`);
  check(png.meterShown, "Meter hidden after transparent PNG refusal");

  // 3. RAW DNG: switches back to Match camera brightness and matches camera preview.
  const raw = await evaluate(`
    await negs.open("sample/DSC_6377.dng");
    await until(() => negs.match().match?.ev != null && !negs.match().solving && negs.idle(), "RAW match");
    const matchRow = document.querySelector("[data-tutorial-path=match]");
    const label = matchRow.querySelector("label > span").textContent;
    matchRow.querySelector(".info").click();
    const tip = document.getElementById("tip").textContent;
    matchRow.querySelector(".info").click();
    const settingsLabel = document.querySelector('label[for="match-new-raws"]').textContent.trim();
    const settingsHint = document.getElementById("match-new-raws-hint").textContent.trim();
    return { raw: negs.source().raw, label, tip, settingsLabel, settingsHint, match: negs.match() };
  `);
  check(raw.raw, "DNG not classified as RAW");
  check(raw.label === "Match camera brightness", `Unexpected RAW label: ${raw.label}`);
  check(raw.tip.includes("camera’s own preview"), `Unexpected RAW tooltip: ${raw.tip}`);
  check(raw.match.active && Number.isFinite(raw.match.match.ev) && raw.match.note.includes("to match the camera"),
    `Unexpected RAW match: ${JSON.stringify(raw.match)}`);
  check(raw.settingsLabel === "Match new photographs to camera brightness", `Unexpected settings label: ${raw.settingsLabel}`);
  check(raw.settingsHint.includes("JPEG, PNG and TIFF"), `Unexpected settings hint: ${raw.settingsHint}`);

  return {
    jpeg: { label: jpeg.label, ev: jpeg.first.match.ev, note: jpeg.first.note, afterFilmEv: jpeg.afterFilm.match.ev },
    transparentPng: { label: png.label, failure: png.match.failure },
    raw: { label: raw.label, ev: raw.match.match.ev, note: raw.match.note },
    settings: { label: raw.settingsLabel, hint: raw.settingsHint },
  };
};
