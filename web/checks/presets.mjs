// Presets in a real page (docs/web-presets-design.md): the step-2 controls
// (development times, Color Management), the ⋯ menu (and its Export LUT), importing a file with
// and without a photograph, refusals, Reset after an import, the export
// dialog's file and link, and an incoming link (arrival, Download, Close,
// Try, with Sample 1 open already, keyboard). Each step reports; any failed
// check fails the run.
//   node web/serve.mjs 8137 &
//   node web/cdp.mjs http://localhost:8137/ web/checks/presets.mjs 3000
//   VIEW=390x844@3m node web/cdp.mjs http://localhost:8137/ web/checks/presets.mjs 3000   (phone)
import { helpers } from "./preset-page.mjs";

export default async ({ evaluate, openTab }) => {
  const log = [], failures = [];
  const check = (name, ok, detail) => { log.push({ name, ok: !!ok, ...(detail === undefined ? {} : { detail }) }); if (!ok) failures.push(name); };
  const ev = (body) => evaluate(body);
  await ev(helpers);

  // Page load: no sample request; the menu works without a photograph.
  const start = await ev(`await engineReady(); await wait(200);
    return { samples: samples(), more: !$("more").disabled, items: [...$("preset-menu").querySelectorAll("button")].map((b) => b.textContent) };`);
  check("no sample request on page load", start.samples.length === 0, start.samples);
  check("⋯ menu has exactly Import preset, Export preset and Export LUT", JSON.stringify(start.items) === JSON.stringify(["Import preset…", "Export preset…", "Export LUT…"]), start.items);
  check("menu enabled without a photograph", start.more);
  const keys = await ev(`
    $("more").focus(); key("ArrowDown", $("more")); await wait(20);
    const first = document.activeElement.id, open = !$("preset-menu").hidden;
    key("ArrowDown"); const second = document.activeElement.id;
    key("Escape"); await wait(20);
    const closed = $("preset-menu").hidden, back = document.activeElement.id;
    $("more").click(); await wait(20); const reopened = !$("preset-menu").hidden;
    document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })); await wait(20);
    return { first, open, second, closed, back, reopened, outside: $("preset-menu").hidden, expanded: $("more").getAttribute("aria-expanded") };`);
  check("menu keyboard: ArrowDown opens on first item, moves, Escape closes and restores focus",
    keys.open && keys.first === "import-preset" && keys.second === "export-preset" && keys.closed && keys.back === "more", keys);
  check("menu closes on an outside press", keys.reopened && keys.outside && keys.expanded === "false", keys);

  // Export LUT: desktop's 33³ CUBE of the film/paper look, downloaded as
  // <film>_<paper>.cube, with or without a photograph.
  const lut = await ev(`
    downloads.length = 0; messages.length = 0;
    $("more").click(); await wait(20); $("export-lut").click();
    const busy = $("export-lut").disabled;
    await until(() => downloads.length, 60000);
    const [file] = await Promise.all(downloads);
    const rows = file?.text.split("\\n").filter((l) => /^[0-9]/.test(l)).length;
    const s = negs.state();
    return { busy, name: file?.name, expected: s.film + "_" + s.paper + ".cube", size: /^LUT_3D_SIZE 33$/m.test(file?.text ?? ""), rows,
             messages: [...messages], enabled: !$("export-lut").disabled };`);
  check("Export LUT downloads <film>_<paper>.cube, 33³ rows", lut.name === lut.expected && lut.size && lut.rows === 33 ** 3, lut);
  check("Export LUT is disabled while it runs and reports when done", lut.busy && lut.enabled && lut.messages.some((m) => m.startsWith("Exported ")), lut);

  // Step 2: development times and Color Management.
  const controls = await ev(`
    const row = $("film-time-row"), portra = row.hidden;
    choose($("film"), "kodak_doublex"); await wait(50);
    const options = [...$("film-time").options].map((o) => o.textContent);
    choose($("film-time"), "6.5"); await wait(50);
    const set = negs.state().params.film_render.development_time;
    choose($("film"), "kodak_portra_400"); await wait(50);
    const reset = negs.state().params.film_render.development_time;
    const gamut = ctl("Output gamut"), input = ctl("Input gamut"), spectral = ctl("Spectral upsampling");
    const d = negs.state().params;
    const defaults = [gamut.querySelector("select").value, input.querySelector("select").value, spectral.querySelector("select").value];
    const before = structuredClone(d.io.output_gamut_compress);
    choose(gamut.querySelector("select"), "cam16ucs");
    const after = negs.state().params.io.output_gamut_compress;
    gamut.querySelector(".reset").click();
    const cat = [...document.querySelectorAll(".ctl.row")].find((r) => r.querySelector("label span")?.textContent === "CAT16 adaptation");
    const sw = cat?.querySelector("input"), catDefault = sw?.checked;
    sw?.click(); const catOff = negs.state().params.settings.use_cat16;
    cat?.querySelector(".reset").click(); const catReset = negs.state().params.settings.use_cat16;
    return { portra, options, set, reset, defaults, keptKnee: JSON.stringify(after.knee) === JSON.stringify(before.knee), algo: after.algorithm,
      resetAlgo: negs.state().params.io.output_gamut_compress.algorithm, cat16: [catDefault, catOff, catReset],
      spectralOptions: [...spectral.querySelectorAll("option")].map((o) => o.value), paperRow: $("paper-time-row").hidden };`);
  check("development picker hidden for a single-time stock", controls.portra && controls.paperRow);
  check("development picker: Profile default and each time in minutes", JSON.stringify(controls.options) === JSON.stringify(["Profile default", "4 min", "5 min", "6.5 min", "9 min", "12 min"]), controls.options);
  check("development picker sets the time; a film change unsets it", controls.set === 6.5 && controls.reset === null, controls);
  check("Color Management choices with engine defaults", controls.defaults.every(Boolean) && controls.defaults[2] === "hanatos2025", controls.defaults);
  check("gamut algorithm change keeps the hidden knee; reset restores", controls.algo === "cam16ucs" && controls.keptKnee && controls.resetAlgo === controls.defaults[0], controls);
  check("CAT16 is on, switches off and resets; four spectral methods", controls.cat16.join() === "true,false,true" && controls.spectralOptions.join() === "hanatos2025,arctic2026beta04,mallett2019,athanor2027", controls);

  // A preset file with stocks, hidden values, Infinity and a RAW WB.
  const PRESET = JSON.stringify({
    simulation: { film_stock: "kodak_doublex", print_paper: "kodak_2302", print_exposure: 1.2345678 },
    film_chemistry: { development_time: 9 }, chemistry: { development_time: 3.5 },
    couplers: { langmuir_donor_k_rgb: ["INF", 0.37, "INF"] }, halation: { scatter_tail_weight: 0.123 },
    input_image: { rgb_to_raw_method: "mallett2019" }, output_gamut_compress: { algorithm: "aces_rgc" },
    load_raw: { white_balance: "tungsten" },
  }).replaceAll('"INF"', "Infinity");

  // Import with an empty editor: applies, then opens Sample 1.
  const empty = await ev(`
    negs.edit("post.brightness", 20);
    $("import-preset").click(); // the chooser; the file arrives as a change
    importFile("Warm afternoon.json", ${JSON.stringify(PRESET)});
    await until(() => negs.presetBusy()); const settled = await settle();
    const s = negs.state();
    return { settled, film: s.film, paper: s.paper, dev: [s.params.film_render.development_time, s.params.print_render.development_time],
      knee: s.params.film_render.dir_couplers.langmuir_donor_k_rgb, wb: s.params.io.raw_white_balance.mode, post: s.params.post.brightness,
      ui: [$("film").value, $("film-time").value, $("paper-time").value, ctl("Output gamut").querySelector("select").value, ctl("Spectral upsampling").querySelector("select").value],
      source: negs.source(), samples: samples(), msg: messages.find((m) => m.startsWith("Applied")), sample: $("sample-select").value };`);
  check("import in an empty editor opens Sample 1", empty.settled && empty.samples.join() === "DSC_6377.dng" && empty.sample === "DSC_6377", empty);
  check("import applies stocks without pairing, dev times, hidden values and Infinity", empty.film === "kodak_doublex" && empty.paper === "kodak_2302"
    && empty.dev.join() === "9,3.5" && empty.knee[0] === null && empty.knee[1] === 0.37, empty);
  check("import keeps Post", empty.post === 20, empty.post);
  check("imported RAW WB develops the sample", empty.wb === "tungsten" && empty.source.wb.mode === "tungsten" && empty.source.current, empty.source);
  check("inspector shows the imported values", empty.ui.join() === "kodak_doublex,9,3.5,aces_rgc,mallett2019", empty.ui);
  check("import acknowledged by name", /Applied “Warm afternoon”/.test(empty.msg), empty.msg);

  // Refusals leave the edit as it was.
  const refused = await ev(`
    const state = negs.state(), before = JSON.stringify(state);
    const results = [];
    for (const [name, text] of [["Broken.json", "{"], ["Jz.json", '{"output_gamut_compress": {"algorithm": "jzazbz"}}'], ["Unknown.json", '{"simulation": {"film_stock": "kodak_nonexistent"}}']]) {
      importFile(name, text); await until(() => negs.presetBusy(), 500); await until(() => !negs.presetBusy());
      results.push(msg());
    }
    return { same: JSON.stringify(negs.state()) === before, differs: differences(state, negs.state()), results, samples: samples().length };`);
  check("refused files leave the edit unchanged", refused.same && refused.samples === 1, refused);
  check("refusals say why", /valid JSON/.test(refused.results[0]) && /jzazbz/.test(refused.results[1]) && /doesn't have the film “kodak_nonexistent”/.test(refused.results[2]), refused.results);

  // A refusal shown while a render or a development is still to come stays up
  // over its frame, and goes by itself.
  const during = await ev(`
    const trial = async (path, value, text) => {
      await settle(); messages.length = 0;
      const n = negs.renders.length;
      negs.edit(path, value); importFile("Refused.json", text);
      await until(() => messages.some((m) => m.startsWith("Couldn’t apply")), 20000);
      await settle(); await wait(100);
      return { frames: negs.renders.length - n, shown: msg() };
    };
    const ev0 = negs.state().params.camera.exposure_compensation_ev;
    const results = [await trial("camera.exposure_compensation_ev", ev0 + 0.5, "x".repeat(3e6)),
      await trial("io.raw_white_balance.mode", "daylight", "{")];
    const gone = await until(() => !msg(), 15000);
    negs.edit("camera.exposure_compensation_ev", ev0); negs.edit("io.raw_white_balance.mode", "as_shot"); await settle();
    return { results, gone };`);
  check("a refusal stays up over the frames that follow it", during.results.every((r) => r.frames > 0 && /^Couldn’t apply “Refused”/.test(r.shown)), during.results);
  check("…and goes by itself", during.gone);

  // Reset after an import: the stocks' defaults, Post reset, stocks kept, RAW developed at As Shot.
  const reset = await ev(`
    negs.rotate(1); await settle();
    negs.reset(); const settled = await settle(); const s = negs.state();
    return { settled, film: s.film, paper: s.paper, rot: s.params.io.rotate_cw, dev: s.params.film_render.development_time, wb: s.params.io.raw_white_balance.mode,
      source: negs.source().wb.mode, post: s.params.post.brightness, algo: s.params.io.output_gamut_compress.algorithm, method: s.params.settings.rgb_to_raw_method };`);
  check("Reset after import keeps film, paper and rotation", reset.settled && reset.film === "kodak_doublex" && reset.paper === "kodak_2302" && reset.rot === 1, reset);
  check("Reset after import clears Lab overrides and Post", reset.dev === null && reset.post === 0 && reset.method === "hanatos2025", reset);
  check("Reset after import develops the RAW at As Shot", reset.wb === "as_shot" && reset.source === "as_shot", reset);

  // Export dialog: snapshot, name, link and file.
  const exp = await ev(`
    importFile("Warm afternoon.json", ${JSON.stringify(PRESET)}); await until(() => negs.presetBusy(), 1000); await settle();
    $("more").click(); $("export-preset").click();
    const opened = $("export-dialog").open, name = $("preset-name").value;
    await until(() => $("preset-link").value);
    const link = $("preset-link").value;
    $("preset-name").value = "Été · 夕方"; $("preset-name").dispatchEvent(new Event("input"));
    await until(() => $("preset-link").value && $("preset-link").value !== link);
    const renamed = $("preset-link").value;
    $("download-preset").click();
    const file = await downloads.at(-1);
    $("preset-name").value = "bad/name"; $("preset-name").dispatchEvent(new Event("input")); await wait(200);
    const invalid = { download: $("download-preset").disabled, copy: $("copy-link").disabled, problem: $("preset-name-problem").textContent };
    const rotBefore = negs.state().params.io.rotate_cw;
    key("r", $("preset-name")); key("r", $("download-preset")); await wait(50);
    const rot = negs.state().params.io.rotate_cw === rotBefore;
    $("export-dialog").querySelector("footer .btn").click(); await wait(50);
    return { opened, name, link, renamed, file, invalid, rot, closed: !$("export-dialog").open, focus: document.activeElement.id, samples: samples().length };`);
  check("export dialog prefilled with the imported name", exp.opened && exp.name === "Warm afternoon", exp.name);
  check("link prepared automatically, for this page", /^http:\/\/localhost:\d+\/#preset=[A-Za-z0-9_-]+$/.test(exp.link), exp.link);
  check("renaming updates the link", exp.renamed !== exp.link);
  check("download is <name>.json in the desktop format", exp.file.name === "Été · 夕方.json" && /"simulation"/.test(exp.file.text) && /Infinity/.test(exp.file.text) && !/"name"/.test(exp.file.text.slice(0, 40)), exp.file.name);
  check("invalid name disables download and link", exp.invalid.download && exp.invalid.copy && /can’t contain/.test(exp.invalid.problem), exp.invalid);
  check("dialog keys don't rotate the photograph", exp.rot, exp.rot);
  check("Close dismisses and restores focus to ⋯", exp.closed && exp.focus === "more", exp);
  // The file says which of its values are the stock's own (`stock_defaults`):
  // applying leaves those to the stock (null), which renders the same. Nothing
  // else may differ.
  const roundTrip = await ev(`
    const before = negs.state(), render = async () => new Uint8Array((await negs.read(256)).rgba);
    const pixels = await render();
    const text = (await downloads.at(-1)).text;
    importFile("Round trip.json", text); await until(() => negs.presetBusy(), 1000); await settle();
    const after = negs.state(), again = await render();
    const stocks = (JSON.parse(text.replaceAll("Infinity", "1e999")).negs_includes.stock_defaults ?? []).map((p) => "params." + p);
    const get = (path) => path.split(".").reduce((o, k) => o?.[k], after);
    const left = (path) => stocks.some((p) => (path === p || path.startsWith(p + ".")) && get(p) == null);
    return { differs: differences(before, after).filter(([path]) => !left(path)), stocks, film: after.film === before.film && after.paper === before.paper,
      rendered: pixels.length > 0 && pixels.length === again.length && pixels.every((v, i) => v === again[i]) };`);
  check("exported file imports back to the same edit", roundTrip.film && !roundTrip.differs.length && roundTrip.rendered, roundTrip);

  // Incoming link, while Sample 1 is open: modal, Download and Close don't apply or fetch samples.
  const incoming = await ev(`
    negs.reset(); await settle();
    const state = negs.state(), before = JSON.stringify(state), sampleCount = samples().length;
    location.hash = new URL(${JSON.stringify(exp.renamed)}).hash;
    await until(() => $("incoming-dialog").open && !$("incoming-try").disabled);
    const shown = { name: $("incoming-name").textContent, stocks: $("incoming-stocks").textContent, hash: location.hash };
    $("incoming-download").click(); const file = await downloads.at(-1);
    key("c", $("incoming-download")); await wait(50);
    const cropping = !!negs.cropSession();
    $("incoming-dialog").querySelector(".dismiss").click(); await wait(100);
    return { shown, file: file.name, cropping, closed: !$("incoming-dialog").open, unchanged: JSON.stringify(negs.state()) === before, differs: differences(state, negs.state()), samples: samples().length - sampleCount };`);
  check("incoming link shows its name and stocks; fragment cleared", incoming.shown.name === "Été · 夕方" && /Double-X.* · /.test(incoming.shown.stocks) && !incoming.shown.hash, incoming.shown);
  check("incoming Download gives the file", incoming.file === "Été · 夕方.json", incoming.file);
  check("incoming Close applies nothing, no sample requests, no editor shortcuts", incoming.closed && incoming.unchanged && incoming.samples === 0 && !incoming.cropping, incoming);
  const tried = await ev(`
    location.hash = new URL(${JSON.stringify(exp.renamed)}).hash;
    await until(() => $("incoming-dialog").open && !$("incoming-try").disabled);
    $("incoming-try").click(); await until(() => negs.presetBusy(), 1000); const settled = await settle(); const s = negs.state();
    return { settled, film: s.film, wb: negs.source().wb.mode, sample: $("sample-select").value, closed: !$("incoming-dialog").open, msg: msg() };`);
  check("Try with Sample 1 already open still applies and develops", tried.settled && tried.film === "kodak_doublex" && tried.wb === "tungsten" && tried.sample === "DSC_6377" && tried.closed, tried);

  // A broken link explains and continues to the editor.
  const broken = await ev(`
    location.hash = "#preset=AQ-broken"; await until(() => $("incoming-dialog").open && !$("incoming-problem").hidden, 5000);
    const reason = $("incoming-reason").textContent;
    $("incoming-problem").querySelector(".btn").click(); await wait(50);
    return { reason, closed: !$("incoming-dialog").open };`);
  check("broken link gives a reason and continues", /damaged|incomplete/.test(broken.reason) && broken.closed, broken);

  // A preset's lab scanner gives way to a chosen paper, Raw negative or, on a
  // slide, Scan film directly, as on desktop; a film change keeps it, and the
  // paper.
  const lab = await ev(`
    const PORTRA = "kodak_portra_400", ENDURA = "kodak_portra_endura", SUPRA = "kodak_supra_endura";
    const scanned = (film, paper) => JSON.stringify({ simulation: { film_stock: film, print_paper: paper }, lab_scan: { active: true, scanner: "frontier" } });
    const pixels = async () => { await settle(); return (await negs.read(256)).rgba.join(); };
    const scan = async (film = PORTRA, paper = ENDURA) => { messages.length = 0; await negs.applyPreset(scanned(film, paper), "Lab"); await settle(); };
    const now = () => { const s = negs.state(); return { film: s.film, paper: s.paper, lab: s.params.lab_scan.active, scan: s.params.io.scan_film }; };
    const menu = () => $("paper").selectedOptions[0]?.textContent;
    const fold = document.querySelectorAll(".stock-fold")[1];
    const tile = (id) => fold.querySelector('.stock-tile[data-id="' + id + '"]');
    const marked = () => fold.querySelectorAll(".stock-tile.selected").length;
    const heading = () => fold.querySelector(".stock-current").textContent;
    negs.setMatch(false); await settle();
    const r = {};
    // What each paper prints of this preset.
    const printed = async (paper) => { await scan(); negs.replaceSettings({ paper, params: { ...negs.state().params, lab_scan: { ...negs.state().params.lab_scan, active: false } } }); return pixels(); };
    const endura = await printed(ENDURA), supra = await printed(SUPRA);
    await scan();
    r.on = { ...now(), menu: menu(), marked: marked(), heading: heading(), paperHidden: fold.hidden && $("paper-row").hidden };
    const scannerPixels = await pixels();
    // The menu, as it shows with the previews off; then the grid again.
    $("previews").click();
    r.on.menuShown = !$("paper-row").hidden;
    choose($("paper"), ENDURA);
    r.same = { ...now(), menu: menu(), marked: marked(), prints: (await pixels()) === endura, differs: endura !== scannerPixels && endura !== supra };
    $("previews").click();
    await scan();
    tile(SUPRA).click();
    r.tile = { ...now(), heading: heading(), prints: (await pixels()) === supra };
    // A paper that isn't Ektar's own.
    await scan(PORTRA, SUPRA);
    choose($("film"), "kodak_ektar_100");
    r.film = now();
    const ektarScanned = await pixels();
    const switchShown = () => !$("scan-film").closest("label").hidden;
    r.film.switchShown = switchShown();
    choose($("paper"), "negs.scanner.raw"); await settle();
    r.raw = { ...now(), menu: menu(), switchShown: switchShown(), changed: (await pixels()) !== ektarScanned, paperHidden: fold.hidden && $("paper-row").hidden };
    await scan("fujifilm_provia_100f");
    r.slide = { ...now(), switch: $("scan-film").checked, switchShown: switchShown(), menu: menu(), paperHidden: fold.hidden && $("paper-row").hidden };
    $("scan-film").click(); await settle();
    r.slideDirect = { ...now(), switch: $("scan-film").checked, menu: menu() };
    await scan("fujifilm_provia_100f");
    choose($("paper"), SUPRA); await settle();
    r.slidePaper = { ...now(), menu: menu() };
    return r;`);
  const printedOn = (r, paper) => r.lab === false && r.scan === false && r.paper === paper;
  check("a preset's lab scanner is named by the Paper menu and grid, its tile marked and no paper's",
    lab.on.lab && lab.on.menu === "Frontier" && lab.on.heading === "Frontier" && lab.on.marked === 1 && !lab.on.paperHidden && lab.on.menuShown, lab.on);
  check("choosing the paper from before the lab scanner prints on it", printedOn(lab.same, "kodak_portra_endura") && lab.same.prints && lab.same.differs
    && /Portra Endura/.test(lab.same.menu) && lab.same.marked > 0, lab.same);
  check("a paper's tile prints on it too", printedOn(lab.tile, "kodak_supra_endura") && lab.tile.prints && /Supra/.test(lab.tile.heading), lab.tile);
  check("a film change keeps the lab scanner and the paper", lab.film.film === "kodak_ektar_100" && lab.film.lab && lab.film.paper === "kodak_supra_endura", lab.film);
  check("Raw negative takes over from the lab scanner, with no switch for a negative",
    !lab.film.switchShown && !lab.raw.lab && lab.raw.scan && lab.raw.menu === "Raw negative" && !lab.raw.switchShown && lab.raw.changed && !lab.raw.paperHidden, lab.raw);
  check("on a slide, Scan film directly takes over from the lab scanner",
    lab.slideDirect.switch && !lab.slideDirect.lab && lab.slideDirect.scan && lab.slideDirect.menu === "Direct slide scan", lab.slideDirect);
  check("a slide under a lab scanner: switch off, paper choosable", lab.slide.lab && !lab.slide.switch && lab.slide.switchShown && lab.slide.menu === "Frontier" && !lab.slide.paperHidden
    && printedOn(lab.slidePaper, "kodak_supra_endura") && /Supra/.test(lab.slidePaper.menu), [lab.slide, lab.slidePaper]);

  // Fresh tab arriving with a link: the modal, no sample request until Try, which opens Sample 1.
  await openTab(exp.renamed.replace(/#/, "?fresh=1#"));
  await new Promise((r) => setTimeout(r, 3000));
  await ev(helpers);
  const fresh = await ev(`
    await engineReady(); await until(() => $("incoming-dialog").open && !$("incoming-try").disabled);
    await wait(300);
    const before = samples().length;
    $("incoming-try").click(); await until(() => negs.presetBusy(), 1000); const settled = await settle();
    return { before, settled, samples: samples(), film: negs.state().film, wb: negs.source()?.wb.mode };`);
  check("fresh tab: modal with zero sample requests before Try", fresh.before === 0, fresh);
  check("fresh tab: Try opens Sample 1 with the look", fresh.settled && fresh.samples.join() === "DSC_6377.dng" && fresh.film === "kodak_doublex" && fresh.wb === "tungsten", fresh);

  return { passed: log.filter((l) => l.ok).length, failed: failures.length, failures, log };
};
