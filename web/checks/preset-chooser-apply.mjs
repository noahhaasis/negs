// Applying presets saved from a choice of settings, in a real page on Sample 1:
// each preset is made with the export dialog (preset-chooser.mjs checks the
// dialog itself) and applied to another edit. Also files and links without the
// key, which apply as they did before there was a choice.
//   node web/serve.mjs 8137 &
//   node web/cdp.mjs http://localhost:8137/ web/checks/preset-chooser-apply.mjs 3000
//   VIEW=390x844@3m node web/cdp.mjs http://localhost:8137/ web/checks/preset-chooser-apply.mjs 3000   (phone)
import { readFileSync } from "node:fs";
import { client } from "../engine.js";
import { dialogHelpers, helpers } from "./preset-page.mjs";

// The engine here, for a file without the key and what it should make of it.
const root = new URL("../../", import.meta.url);
const catalog = JSON.parse(readFileSync(new URL("web/catalog.json", root), "utf8"));
const wasm = await import("../pkg/spektrafilm_wasm.js");
await wasm.default({ module_or_path: readFileSync(new URL("web/pkg/spektrafilm_wasm_bg.wasm", root)) });
for (const p of catalog.profiles) wasm.registerData(`profiles/${p.id}.json`, readFileSync(new URL(`data/profiles/${p.id}.json`, root)));
const engine = client(wasm, "cpu");

const PORTRA = "kodak_portra_400", ENDURA = "kodak_portra_endura";
const border = (style) => ({ enabled: true, style, export: false, instagram: true, width: 0.05, filmWidth: 0.02, line: 0.006, color: "#123456", lineColor: "#abcdef" });
const source = { film: PORTRA, paper: ENDURA, border: border("keyline"), edits: {
  "camera.lens_blur_um": 4, "enlarger.print_exposure": 1.2, "film_render.grain.amount": 1.3, "scanner.lens_blur": 0.5,
  "camera.auto_exposure_method": "matrix", "prep.highlights": -20, "vignette.amount": -30,
} };
// Another photograph: other values everywhere the source has one, and a border.
const other = { film: "kodak_ektar_100", paper: "kodak_supra_endura", border: { ...border("solid"), width: 0.02, color: "#ffffff", export: true, instagram: false }, edits: {
  "camera.lens_blur_um": 9, "enlarger.print_exposure": 0.7, "camera.exposure_compensation_ev": 1, "scanner.lens_blur": 2,
  "camera.auto_exposure_method": "median", "prep.highlights": 30, "prep.contrast": 15, "vignette.amount": 40,
} };

export default async ({ evaluate }) => {
  const log = [], failures = [];
  const check = (name, ok, detail) => { log.push({ name, ok: !!ok, ...(detail === undefined ? {} : { detail }) }); if (!ok) failures.push(name); };
  const ev = (body) => evaluate(body);
  await ev(helpers + dialogHelpers);
  await ev(`
    globalThis.develops = 0;
    const print = console.log;
    console.log = (...a) => { if (String(a[0]).startsWith("developed ")) develops++; print(...a); };
    await engineReady(); negs.openSample(); await until(() => negs.source()); await settle();
    negs.setMatch(false); await settle();
    globalThis.snapshot = () => { const s = negs.state(); return { film: s.film, paper: s.paper, params: s.params, border: negs.border() }; };
    globalThis.use = async (edit) => { negs.start(edit.film, edit.paper, edit.edits); negs.border(edit.border ?? { enabled: false }); await wait(30); await settle(); };
    // A preset of 'edit' with the dialog's choice 'ops': its file and link.
    globalThis.make = async (edit, ops) => {
      await use(edit); await openExport(); tick(ops); await prepared();
      const file = await downloadPreset(), link = $("preset-link").value;
      await closeExport();
      return { text: file.text, link };
    };
    globalThis.applied = async (name) => {
      const done = await until(() => messages.some((m) => m.includes("“" + name + "”")), 30000);
      await settle();
      return done && messages.find((m) => m.includes("“" + name + "”"));
    };
    // 'text' imported over 'edit': what changed, and the RAW developments.
    globalThis.apply = async (text, edit, name = "Chosen") => {
      await use(edit);
      const before = snapshot(), count = develops;
      messages.length = 0;
      importFile(name + ".json", text);
      const message = await applied(name);
      const after = snapshot();
      return { message, before, after, changed: differences(before, after), developed: develops - count, wb: negs.source().wb.mode };
    };
    return true;`);
  const make = (edit, ops) => ev(`return make(${JSON.stringify(edit)}, ${JSON.stringify(ops)});`);
  const apply = (text, edit, name) => ev(`return apply(${JSON.stringify(text)}, ${JSON.stringify(edit)}, ${JSON.stringify(name)});`);
  const get = (object, path) => path.split(".").reduce((o, k) => o?.[k], object);
  const near = (a, b) => typeof a === "number" ? Math.fround(a) === Math.fround(b) : a === b;
  const has = (state, values) => Object.entries(values).every(([path, v]) => near(get(state, path), v));
  const paths = (r) => r.changed.map(([p]) => p).sort();
  const includes = (preset) => JSON.parse(preset.text).negs_includes;
  const brief = (r) => ({ message: r.message, changed: r.changed, developed: r.developed, wb: r.wb });
  const off = [["all", false]];

  // ---- What is ticked arrives -------------------------------------------------

  const daylight = { ...source, edits: { ...source.edits, "io.raw_white_balance.mode": "daylight" } };
  const everything = await make(daylight, [["all", true]]);
  const whole = await apply(everything.text, other);
  check("everything ticked: the other photograph gets the whole edit and border", whole.message?.startsWith("Applied")
    && has(whole.after, { film: PORTRA, paper: ENDURA, "params.camera.lens_blur_um": 4, "params.enlarger.print_exposure": 1.2, "params.camera.exposure_compensation_ev": 0,
      "params.scanner.lens_blur": 0.5, "params.prep.highlights": -20, "params.prep.contrast": 0, "params.vignette.amount": -30,
      "params.camera.auto_exposure_method": "matrix", "params.io.raw_white_balance.mode": "daylight" })
    && JSON.stringify(whole.after.border) === JSON.stringify({ ...whole.after.border, ...source.border }), brief(whole));

  const except = await make(source, [...off, ["group", "lab"], ["row", "lab", "camera.lens_blur_um"]]);
  const excepted = await apply(except.text, other);
  check("one setting unticked stays the other photograph's, with Everything else ticked",
    includes(except).lab.except?.join() === "camera.lens_blur_um"
    && has(excepted.after, { "params.camera.lens_blur_um": 9, "params.enlarger.print_exposure": 1.2, "params.film_render.grain.amount": 1.3, "params.camera.exposure_compensation_ev": 0 }),
    brief(excepted));
  check("groups left out don't change: stocks, Scan, metering, Prep, vignette, border",
    has(excepted.after, { film: other.film, paper: other.paper, "params.scanner.lens_blur": 2, "params.camera.auto_exposure_method": "median",
      "params.prep.highlights": 30, "params.prep.contrast": 15, "params.vignette.amount": 40 })
    && !paths(excepted).some((p) => p.startsWith("border.")), brief(excepted));

  const single = await make(source, [...off, ["row", "lab", "enlarger.print_exposure"]]);
  const one = await apply(single.text, other);
  check("a single setting changes that setting only", paths(one).join() === "params.enlarger.print_exposure"
    && near(one.after.params.enlarger.print_exposure, 1.2), brief(one));

  for (const style of ["solid", "film", "keyline", "35mm"]) {
    const preset = await make({ ...source, border: border(style) }, [...off, ["group", "border"]]);
    const r = await apply(preset.text, other);
    const drawn = await ev(`return !!negs.borderLayout();`);
    const kept = includes(preset);
    check(`border only, ${style}: all nine settings arrive, nothing else changes, and it is drawn`,
      Object.entries(border(style)).every(([k, v]) => r.after.border[k] === v) && paths(r).every((p) => p.startsWith("border.")) && drawn
      && kept.border.style === (style === "solid" ? "white" : style) && !kept.lab && !kept.scan && kept.film === false && kept.paper === false,
      { ...brief(r), drawn, file: kept });
  }

  const filmOnly = await make(source, [...off, ["row", "film", "film"]]);
  const filmed = await apply(filmOnly.text, other);
  check("film without paper: the film changes, the paper stays", filmed.after.film === PORTRA && filmed.after.paper === other.paper
    && paths(filmed).join() === "film", brief(filmed));

  const labOnly = await make(source, [...off, ["group", "lab"]]);
  const lab = await apply(labOnly.text, { ...other, film: "ilford_hp5_plus", paper: "ilford_mgrc_deluxe_grade2" });
  check("Lab without film onto another film: its film and paper stay, the Lab values arrive",
    has(lab.after, { film: "ilford_hp5_plus", paper: "ilford_mgrc_deluxe_grade2", "params.camera.lens_blur_um": 4, "params.enlarger.print_exposure": 1.2,
      "params.film_render.grain.amount": 1.3, "params.camera.exposure_compensation_ev": 0, "params.scanner.lens_blur": 2 }), brief(lab));

  // ---- White balance ------------------------------------------------------------

  const tungsten = { ...other, edits: { ...other.edits, "io.raw_white_balance.mode": "tungsten" } };
  const unbalanced = await apply(labOnly.text, tungsten);
  check("a preset without white balance doesn't develop the RAW again", unbalanced.developed === 0 && unbalanced.wb === "tungsten"
    && unbalanced.after.params.io.raw_white_balance.mode === "tungsten", brief(unbalanced));
  const balance = await make(daylight, [...off, ["group", "white_balance"]]);
  const balanced = await apply(balance.text, tungsten);
  check("one with white balance develops it once", balanced.developed === 1 && balanced.wb === "daylight"
    && paths(balanced).join() === "params.camera.auto_exposure_method,params.io.raw_white_balance.mode", brief(balanced));

  // ---- Without the key: as before -------------------------------------------------

  const params = structuredClone(catalog.defaults);
  params.camera.lens_blur_um = 4;
  params.enlarger.print_exposure = 1.2;
  const old = await engine.exportPreset(PORTRA, ENDURA, JSON.stringify(params));
  const before = await apply(old, other, "Old");
  const expected = await engine.importPreset(old, JSON.stringify(before.before.params), before.before.film, before.before.paper);
  const wanted = JSON.parse(expected.params);
  const flat = (o, p, out) => { if (o && typeof o === "object") for (const [k, v] of Object.entries(o)) flat(v, p ? `${p}.${k}` : k, out); else out[p] = o; return out; };
  const x = flat(wanted, "", {}), y = flat(before.after.params, "", {});
  const unlike = Object.keys({ ...x, ...y }).filter((k) => !near(x[k] ?? null, y[k] ?? null));
  check("a file without the key has no choice in it", !old.includes("negs_includes") && expected.includes === undefined);
  check("an old file applies as before: its stocks and all its Lab settings; Prep and border stay the photograph's",
    !unlike.length && has(before.after, { film: PORTRA, paper: ENDURA, "params.camera.lens_blur_um": 4, "params.camera.exposure_compensation_ev": 0,
      "params.scanner.lens_blur": 0, "params.prep.highlights": 30, "params.prep.contrast": 15 })
    && !paths(before).some((p) => p.startsWith("border.")), { ...brief(before), unlike });

  // ---- Links --------------------------------------------------------------------

  const open = (link) => ev(`
    location.hash = new URL(${JSON.stringify(link)}).hash;
    await until(() => $("incoming-dialog").open && !$("incoming-try").disabled, 10000);
    return { name: $("incoming-name").textContent, stocks: $("incoming-stocks").textContent };`);
  const tryIt = (name) => ev(`
    const before = snapshot();
    messages.length = 0;
    $("incoming-try").click();
    const message = await applied(${JSON.stringify(name)});
    return { message, before, after: snapshot(), changed: differences(before, snapshot()) };`);
  const oldLink = await ev(`const { encodeLink, linkUrl } = await import("./presets.js"); return linkUrl(location, await encodeLink("Old", ${JSON.stringify(old)}));`);
  await ev(`await use(${JSON.stringify(other)});`);
  const oldShown = await open(oldLink);
  const linked = await tryIt("Old");
  check("an old link names its stocks and applies as the old file does", /Portra 400.* · /.test(oldShown.stocks)
    && JSON.stringify(linked.after) === JSON.stringify(before.after), { shown: oldShown, differs: await ev(`return differences(${JSON.stringify(before.after)}, snapshot());`) });

  await ev(`await use(${JSON.stringify(other)});`);
  const labShown = await open(labOnly.link);
  check("a link without a film says what it holds and that the photo's film stays",
    /Lab/.test(labShown.stocks) && /keeps the photo’s film/i.test(labShown.stocks) && !/Portra|Ektar/.test(labShown.stocks), labShown);
  const labTried = await tryIt("Kodak Portra 400");
  check("trying it keeps the film, paper and border", has(labTried.after, { film: other.film, paper: other.paper, "params.camera.lens_blur_um": 4 })
    && !paths(labTried).some((p) => p.startsWith("border.")), { message: labTried.message, changed: labTried.changed });

  // ---- Refused files ------------------------------------------------------------

  const broken = JSON.parse(everything.text);
  const refusals = [
    ["a choice that isn't an object", JSON.stringify({ ...broken, negs_includes: 5 })],
    ["an unknown film, with a border", JSON.stringify({ ...JSON.parse(everything.text.replaceAll("Infinity", "1e9")), simulation: { film_stock: "kodak_nonexistent" } })],
    ["a cut-off file", everything.text.slice(0, everything.text.length >> 1)],
  ];
  for (const [what, text] of refusals) {
    const r = await apply(text, other, "Refused");
    check(`refused (${what}): says why; edit and border as they were`, r.message?.startsWith("Couldn’t apply") && !r.changed.length, brief(r));
  }

  // ---- Settings the page has no control for ----------------------------------------

  const KNEE = "io.output_gamut_compress.knee";
  const knee = JSON.stringify({ output_gamut_compress: { knee: [0.6, 1.2, 1.5] }, negs_includes: { scan: { only: [KNEE] } } });
  const given = await apply(knee, other, "Knee");
  const listed = await ev(`await openExport(); tick([["all", true]]); openGroup("scan"); await prepared();
    const found = !!entryBox("${KNEE}"), title = entryBox("${KNEE}")?.closest(".pg-row").textContent;
    if (!found) return { found, knee: negs.state().params.io.output_gamut_compress.knee, rows: [...document.querySelectorAll("#preset-groups input[data-entry]")].map((i) => i.dataset.entry) };
    entryBox("${KNEE}").click(); await prepared(); const file = await downloadPreset(); await closeExport();
    return { found, title, scan: JSON.parse(file.text).negs_includes.scan };`);
  check("a setting without a control is listed, and can be left out", has(given.after, { [`params.${KNEE}.0`]: 0.6, [`params.${KNEE}.2`]: 1.5 })
    && listed.found && listed.scan?.except?.join() === KNEE, { ...listed, changed: given.changed });

  return { passed: log.filter((l) => l.ok).length, failed: failures.length, failures, log };
};
