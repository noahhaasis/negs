// node --test web/checks/preset-edits.test.mjs   (after bash web/build.sh)
// Choosing what a preset saves (web/preset-edits.js): the changed settings in
// the engine's groups (web/catalog.json), the ticks, the selection and the
// border, and both through the shared exporter and importer (web/pkg).
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { client } from "../engine.js";
import { PREP_SECTIONS, SECTIONS, OUTPUT_SECTIONS } from "../controls.js";
import { DEFAULT_BORDER, STYLES } from "../border.js";
import {
  GROUP_IDS, NEVER_OFFERED, borderFromFile, borderSummary, borderToFile, canOpen, canSave, changedSettings, exportArguments, groupTick,
  groupValue, hasRest, presetChoice, rememberedGroups, selectionOf, setAll, toggleGroup, toggleRest, toggleRow,
} from "../preset-edits.js";

const root = join(dirname(fileURLToPath(import.meta.url)), "../..");
const catalog = JSON.parse(readFileSync(join(root, "web/catalog.json"), "utf8"));
const wasm = await import("../pkg/spektrafilm_wasm.js");
await wasm.default({ module_or_path: readFileSync(join(root, "web/pkg/spektrafilm_wasm_bg.wasm")) });
for (const p of catalog.profiles) wasm.registerData(`profiles/${p.id}.json`, readFileSync(join(root, `data/profiles/${p.id}.json`)));
const engine = client(wasm, "cpu");

const PORTRA = "kodak_portra_400", ENDURA = "kodak_portra_endura", HP5 = "ilford_hp5_plus";
const stockOf = (id) => catalog.profiles.find((p) => p.id === id);

const get = (object, path) => path.split(".").reduce((o, k) => o?.[k], object) ?? null;
function set(object, path, value) {
  const keys = path.split(".");
  let o = object;
  for (const k of keys.slice(0, -1)) o = o[k];
  o[keys.at(-1)] = value;
}
// The defaults with `edits` ({ path: value }).
function edited(edits = {}) {
  const params = structuredClone(catalog.defaults);
  for (const [path, value] of Object.entries(edits)) set(params, path, value);
  return params;
}
const rows = (params, film = PORTRA, paper = ENDURA) => changedSettings({ catalog, film, paper, params });
const table = (params, film) => rows(params, film).map((r) => [r.group, r.title, r.value]);
const choose = (params, { film = PORTRA, paper = ENDURA, border = DEFAULT_BORDER, remembered } = {}) =>
  presetChoice({ catalog, film, paper, params, border, remembered });
const group = (choice, id) => choice.groups.find((g) => g.id === id);

// A change in every group.
const MANY = {
  "camera.exposure_compensation_ev": 0.5,
  "camera.lens_blur_um": 4,
  "camera.diffusion_filter.active": true,
  "camera.diffusion_filter.strength": 0.8,
  "film_render.grain.amount": 1.3,
  "film_render.halation.active": false,
  "enlarger.print_exposure": 1.2,
  "enlarger.m_filter_shift": -3,
  "enlarger.diffusion_filter.filter_family": "cinebloom",
  "scanner.lens_blur": 0.5,
  "scanner.unsharp_mask.1": 1.1,
  "io.output_gamut_compress.algorithm": "aces_rgc",
  "camera.auto_exposure_method": "matrix",
  "io.raw_white_balance.mode": "daylight",
  "prep.highlights": -20,
  "prep.saturation": 12,
  "vignette.amount": -30,
  "vignette.feather": 70,
};

test("nothing changed lists nothing", () => {
  assert.deepEqual(rows(edited()), []);
  const choice = choose(edited());
  assert.deepEqual(choice.groups.map((g) => [g.id, g.title, groupTick(g), groupValue(g), canOpen(g)]), [
    ["film", "Film and paper", "on", `Kodak Portra 400 on ${stockOf(ENDURA).name}`, true],
    ["lab", "Lab", "on", "at default", false],
    ["scan", "Scan", "on", "at default", false],
    ["white_balance", "White balance and metering", "on", "at default", false],
    ["prep", "Prep tone, color and detail", "off", "nothing set", false],
    ["vignette", "Vignette", "on", "at default", false],
    ["border", "Border", "off", "no border", false],
  ]);
  assert.deepEqual(group(choice, "film").rows.map((r) => [r.title, r.value, r.hidden]),
    [["Film", "Kodak Portra 400", false], ["Paper", stockOf(ENDURA).name, false]]);
});

test("many changes are listed in the engine's groups with desktop's titles", () => {
  // In the inspector's order.
  assert.deepEqual(table(edited(MANY)), [
    ["white_balance", "White balance", "Daylight"],
    ["white_balance", "Metering", "Matrix"],
    ["prep", "Highlights", "-20"],
    ["prep", "Saturation", "+12"],
    ["lab", "Exposure compensation", "+0.5"],
    ["lab", "Lens blur (µm)", "4"],
    ["lab", "Lens Diffusion", "On"],
    ["lab", "Lens Diffusion · Strength", "0.8"],
    ["lab", "Grain · Amount", "1.3"],
    ["lab", "Halation", "Off"],
    ["lab", "Enlarger · Print exposure", "1.2"],
    ["lab", "Enlarger · Magenta shift", "-3"],
    ["lab", "Print Diffusion · Filter", "CineBloom"],
    ["scan", "Scanner · Lens blur (px)", "0.5"],
    ["scan", "Scanner · Unsharp amount", "1.1"],
    ["scan", "Color Management · Output gamut", "ACES RGC"],
    ["vignette", "Vignette · Amount", "-30"],
    ["vignette", "Vignette · Feather", "70"],
  ]);
  assert.ok(rows(edited(MANY)).every((r) => !r.hidden));
  assert.equal(rows(edited(MANY)).find((r) => r.title.startsWith("Scanner · Unsharp")).entry, "scanner.unsharp_mask.1");
});
test("a black-and-white film's grain is one channel", () => {
  const params = edited({
    "film_render.grain.rms_granularity": [20, 20, 20],
    "film_render.grain.particle_scale_sublayers": [1.2, 0.4, 0.25],
    "camera.color_filter": "hoya_y2",
  });
  assert.deepEqual(table(params, HP5), [
    ["lab", "Color filter", "Yellow"],
    ["lab", "Grain · Granularity", "20"],
    ["lab", "Grain · Grain size", "1.2 / 0.4 / 0.25"],
  ]);
  assert.equal(table(params, PORTRA)[1][2], "20 / 20 / 20");
});

test("a slide film isn't printed, and scanning it directly has no row", () => {
  const slide = catalog.profiles.find((p) => !p.paper && p.positive);
  const params = edited({ "io.scan_film": true });
  assert.deepEqual(rows(params, slide.id), []);
  const film = group(choose(params, { film: slide.id }), "film");
  assert.deepEqual(film.rows.map((r) => r.value), [slide.name, "not printed"]);
  assert.equal(groupValue(film), `${slide.name}, not printed`);
  assert.deepEqual(film.rows[1].paths, ["io.scan_film", "lab_scan.active", "lab_scan.scanner"]);
});

test("development times are listed once chosen", () => {
  const params = edited({ "film_render.development_time": 14, "print_render.development_time": 5.5 });
  assert.deepEqual(table(params, HP5), [["lab", "Film development", "14 min"], ["lab", "Print development", "5.5 min"]]);
});

test("one grain array is one row, whichever channel changed", () => {
  const stock = stockOf(PORTRA).grain;
  const uniformity = [stock.uniformity[0], 0.5, stock.uniformity[2]];
  const found = rows(edited({ "film_render.grain.uniformity": uniformity }));
  assert.deepEqual(found, [{
    group: "lab", entry: "film_render.grain.uniformity", paths: ["film_render.grain.uniformity"],
    title: "Grain · Uniformity", value: "0.97 / 0.5 / 0.97", hidden: false,
  }]);
  // The film's own, written out: unchanged, and left to the film again.
  const own = edited({ "film_render.grain.uniformity": [...stock.uniformity] });
  assert.deepEqual(rows(own), []);
  assert.equal(choose(own).params.film_render.grain.uniformity, null);
  // On another film those numbers are a change.
  assert.equal(rows(own, HP5).length, 1);
});

test("white balance's mode, temperature and tint are one row", () => {
  const custom = edited({ "io.raw_white_balance": { mode: "custom", temperature: 5200, tint: 1.02 } });
  assert.deepEqual(rows(custom), [{
    group: "white_balance", entry: "io.raw_white_balance",
    paths: ["io.raw_white_balance.mode", "io.raw_white_balance.temperature", "io.raw_white_balance.tint"],
    title: "White balance", value: "Custom, 5200 K, 1.02", hidden: false,
  }]);
  assert.deepEqual(table(edited({ "io.raw_white_balance.mode": "tungsten" })), [["white_balance", "White balance", "Tungsten (2850 K)"]]);
  assert.equal(rows(edited({ "io.raw_white_balance.temperature": 3000 })).length, 1);
});

test("lab scanner settings don't count while the scanner is off", () => {
  const settings = { "lab_scan.keys.c": 2, "lab_scan.contrast": 1, "lab_scan.auto": "color", "lab_scan.tuning.gamma": 1.3 };
  assert.deepEqual(rows(edited(settings)), []);
  assert.equal(groupValue(group(choose(edited(settings)), "scan")), "at default");
  assert.equal(rows(edited({ ...settings, "lab_scan.active": true })).length, 4);
});

test("the colour tunings don't count on a black-and-white film", () => {
  const params = edited({ "lab_scan.active": true, "lab_scan.tuning.saturation": 1.5, "lab_scan.tuning.shadow_tint": [0.1, 0, -0.1],
    "lab_scan.tuning.gamma": 1.3 });
  assert.deepEqual(rows(params, HP5).map((r) => r.entry), ["lab_scan.tuning.gamma"]);
  assert.equal(rows(params, PORTRA).length, 3);
});

test("a vignette's shape doesn't count while its amount is 0", () => {
  const shape = { "vignette.midpoint": 10, "vignette.roundness": 20, "vignette.feather": 30 };
  assert.deepEqual(rows(edited(shape)), []);
  assert.equal(groupValue(group(choose(edited(shape)), "vignette")), "at default");
  assert.equal(rows(edited({ ...shape, "vignette.amount": 25 })).length, 4);
});

test("the vignette is judged as the engine judges it, in f32", () => {
  // An f32 1e-6 written out in f64 is under 1e-6 there, and still renders.
  for (const [amount, listed] of [
    [5e-7, []],
    [Math.fround(1e-6), ["vignette.amount", "vignette.midpoint"]],
    [1e-6, ["vignette.amount", "vignette.midpoint"]],
  ]) {
    const found = rows(edited({ "vignette.amount": amount, "vignette.midpoint": 10 }));
    assert.deepEqual(found.map((r) => r.entry).sort(), listed, `${amount}`);
  }
});

test("a stock's own development time isn't a change", async () => {
  const mgrc = "ilford_mgrc_deluxe_grade2";
  // The film, its paper, and another time of each family they have.
  for (const [film, paper, others] of [
    [PORTRA, ENDURA, {}],
    [HP5, mgrc, { "film_render.development_time": 9.5 }],
    ["kodak_doublex", "kodak_2302", { "film_render.development_time": 5, "print_render.development_time": 7 }],
  ]) {
    // A whole preset writes them out as numbers.
    const whole = await engine.exportPreset(film, paper, JSON.stringify(edited()));
    const params = JSON.parse((await engine.importPreset(whole, JSON.stringify(edited()), film, paper)).params);
    for (const path of ["film_render.development_time", "print_render.development_time"]) {
      assert.equal(get(params, path) !== null, path in others, `${film}: ${path}`);
    }
    assert.deepEqual(rows(params, film, paper), [], film);
    assert.deepEqual(group(choose(params, { film, paper }), "lab").rows, [], film);
    for (const [path, time] of Object.entries(others)) {
      const changed = structuredClone(params);
      set(changed, path, time);
      assert.deepEqual(rows(changed, film, paper).map((r) => [r.entry, r.value]), [[path, `${time} min`]], film);
      const choice = choose(changed, { film, paper });
      setAll(choice, true);
      const file = JSON.parse((await engine.exportPreset(...exportArguments(choice))).replaceAll("Infinity", "null"));
      const section = path.startsWith("film_render") ? "film_chemistry" : "chemistry";
      assert.equal(file[section].development_time, time, `${film}: ${path}`);
    }
  }
});

test("settings without a control are marked rows, never left out", () => {
  const params = edited({
    "lab_scan.active": true,
    "lab_scan.scanner": "noritsu",
    "lab_scan.keys.c": 2,
    "lab_scan.tuning.gamma": 1.3,
    "lab_scan.tuning.shadow_tint": [0.1, 0, -0.1],
    "lab_scan.auto": "color",
    "settings.use_cat16": false,
    "settings.spectral_gaussian_blur": 0.3,
    "io.output_gamut_compress.knee": [0.6, 1.2, 1.5],
    "io.input_gamut_compress.knee": [0.7, 1.1, 1.3],
    "film_render.grain.density_min": [0.05, 0.06, 0.07],
    "film_render.halation.boost_ev": 0.7,
    "film_render.dir_couplers.gamma_interlayer_g_to_rb": [0.11, 0.22],
    "film_render.dir_couplers.langmuir_donor_k_rgb": [null, 0.37, null],
    "film_render.glare.percent": 0.05,
    "print_render.glare.percent": 0.05,
  });
  const found = rows(params);
  assert.deepEqual(found.filter((r) => r.hidden).map((r) => [r.group, r.title, r.value]), [
    ["scan", "Shadow tint", "0.1 / 0 / -0.1"],
    ["lab", "DIR Couplers · Gamma interlayer g to rb", "0.11 / 0.22"],
    ["lab", "DIR Couplers · Langmuir donor k rgb", "∞ / 0.37 / ∞"],
    ["lab", "Grain · Minimum density", "0.05 / 0.06 / 0.07"],
    ["lab", "Halation · Boost ev", "0.7"],
    ["scan", "Input gamut · Knee", "0.7 / 1.1 / 1.3"],
    ["scan", "Output gamut · Knee", "0.6 / 1.2 / 1.5"],
    ["scan", "Color Management · Spectral gaussian blur", "0.3"],
  ]);
  // The print's glare, CAT16 and the Lab Scanner section's settings have
  // controls, the last under desktop's names. The film's glare isn't in a file: no row.
  assert.deepEqual(found.filter((r) => !r.hidden).map((r) => [r.title, r.value]), [
    ["Glare · Amount", "0.05"], ["Color Management · CAT16 adaptation", "Off"], ["Cyan key", "+2"], ["Auto balance", "Density + Colour"], ["Scanner gamma", "1.3"],
  ]);
  // The lab scanner goes with the paper, and is named there.
  const film = group(choose(params), "film");
  assert.deepEqual([film.rows[1].value, film.rows[1].hidden, groupValue(film)], ["Noritsu", false, "Kodak Portra 400 on Noritsu"]);
});

test("CAT16 and the lens diffusion's Core size are ordinary rows", () => {
  const found = rows(edited({ "settings.use_cat16": false, "camera.diffusion_filter.active": true, "camera.diffusion_filter.core_size": 2.5 }));
  assert.deepEqual(found.filter((r) => r.entry !== "camera.diffusion_filter.active").map((r) => [r.group, r.entry, r.title, r.hidden]), [
    ["lab", "camera.diffusion_filter.core_size", "Lens Diffusion · Core size", false],
    ["scan", "settings.use_cat16", "Color Management · CAT16 adaptation", false],
  ]);
});

// The engine's groups say what a preset carries: each path, changed, shows.
test("every setting a preset carries shows when changed", () => {
  const other = (path, value) => {
    if (path === "io.raw_white_balance.mode") return "custom";
    if (Array.isArray(value)) return value.map((v) => (v ?? 1) + 0.5);
    if (typeof value === "boolean") return !value;
    if (typeof value === "number") return value + 1.5;
    if (typeof value === "string") return `${value}_other`;
    // Unset: a value the film doesn't have.
    if (path.startsWith("film_render.grain.")) return [0.111, 0.222, 0.333];
    if (path.includes("gamma_samelayer_rgb") || path.includes("halation.halation_")) return [9, 9, 9];
    if (path.includes("gamma_interlayer")) return [9, 9];
    return 9;
  };
  let checked = 0;
  for (const { id, paths } of catalog.preset_groups) {
    for (const path of paths) {
      if (id === "paper") continue;
      // The vignette's shape shows with an amount only, the lab scanner's
      // settings with the scanner on.
      const base = path.startsWith("vignette.") ? { "vignette.amount": 10 }
        : path.startsWith("lab_scan.") && path !== "lab_scan.active" ? { "lab_scan.active": true } : {};
      const params = edited({ ...base, [path]: other(path, get(catalog.defaults, path)) });
      assert.ok(rows(params).some((r) => r.paths.includes(path) || r.entry.startsWith(`${path}.`)), path);
      checked++;
    }
  }
  assert.ok(checked > 150, `${checked} paths`);
});

test("every setting with a control has a group, or is never offered", () => {
  const paths = [];
  for (const section of [...PREP_SECTIONS, ...SECTIONS, ...OUTPUT_SECTIONS]) {
    for (const c of section.controls ?? []) if (c.path) paths.push(c.path);
    for (const g of section.groups ?? []) {
      if (g.enable) paths.push(g.enable);
      for (const c of g.controls) if (c.path) paths.push(c.path);
    }
  }
  const carried = catalog.preset_groups.flatMap((g) => g.paths);
  assert.ok(paths.length > 100);
  for (const path of paths) {
    const grouped = carried.some((leaf) => path === leaf || path.startsWith(`${leaf}.`));
    assert.notEqual(grouped, NEVER_OFFERED.includes(path), `${path}: a group or NEVER_OFFERED, not both`);
  }
  for (const path of NEVER_OFFERED) assert.ok(paths.includes(path), path);
});

test("a scanned negative offers nothing of its frame", () => {
  const params = edited({ ...MANY, "workflow.route": "input > convert-film > print > scan" });
  const choice = choose(params, { border: { ...DEFAULT_BORDER, enabled: true } });
  assert.deepEqual([groupValue(group(choice, "prep")), groupTick(group(choice, "prep"))], ["not on a negative", "off"]);
  assert.deepEqual(group(choice, "white_balance").rows.map((r) => r.title), ["Metering"]);
  const lab = group(choice, "lab").rows.map((r) => r.entry);
  assert.ok(!lab.includes("enlarger.print_exposure") && !lab.includes("enlarger.m_filter_shift"));
  assert.equal(selectionOf(choice).prep, undefined);
});

// Two rows in each group that has rows, and a border.
const TWO = {
  "camera.lens_blur_um": 4, "enlarger.print_exposure": 1.2,
  "scanner.lens_blur": 0.5, "settings.use_cat16": false,
  "camera.auto_exposure_method": "matrix", "io.raw_white_balance.mode": "daylight",
  "prep.highlights": -20, "prep.saturation": 12,
  "vignette.amount": -30, "vignette.feather": 70,
};
const BORDER_ON = { ...DEFAULT_BORDER, enabled: true };

test("the selection says each group's ticks", () => {
  const all = choose(edited(TWO), { border: BORDER_ON });
  for (const id of GROUP_IDS) {
    if (id === "border") continue;
    const n = group(all, id).rows.length;
    assert.equal(n, 2, id);
    for (let pattern = 0; pattern < 2 ** (n + Number(hasRest(id))); pattern++) {
      const choice = choose(edited(TWO), { border: BORDER_ON });
      setAll(choice, false);
      const ticked = [0, 1].map((i) => !!(pattern & (1 << i)));
      const rest = !!(pattern & 4);
      ticked.forEach((on, i) => on && toggleRow(choice, id, i));
      if (rest) toggleRest(choice, id);
      const entries = group(choice, id).rows.map((r) => r.entry);
      const expected = { film: false, paper: false };
      if (id === "film") [expected.film, expected.paper] = ticked;
      else if (rest) expected[id] = { except: entries.filter((_, i) => !ticked[i]) };
      else if (ticked.some(Boolean)) expected[id] = { only: entries.filter((_, i) => ticked[i]) };
      assert.deepEqual(selectionOf(choice), expected, `${id} ${pattern}`);
      const every = [...ticked, ...(hasRest(id) ? [rest] : [])];
      assert.equal(groupTick(group(choice, id)), every.every(Boolean) ? "on" : every.some(Boolean) ? "mixed" : "off", `${id} ${pattern}`);
      assert.equal(canSave(choice), every.some(Boolean));
      assert.equal(exportArguments(choice)[4], undefined, "no border unticked");
    }
  }
});

test("the selection says which groups are ticked", () => {
  for (let pattern = 0; pattern < 2 ** GROUP_IDS.length; pattern++) {
    const choice = choose(edited(TWO), { border: BORDER_ON });
    setAll(choice, false);
    const on = GROUP_IDS.filter((_, i) => pattern & (1 << i));
    for (const id of on) toggleGroup(choice, id);
    const expected = { film: on.includes("film"), paper: on.includes("film") };
    for (const id of on) if (id !== "film" && id !== "border") expected[id] = { except: [] };
    assert.deepEqual(selectionOf(choice), expected);
    assert.equal(canSave(choice), on.length > 0);
    assert.equal(exportArguments(choice)[4] !== undefined, on.includes("border"));
    assert.deepEqual(rememberedGroups(choice), on);
  }
});

test("ticks make a dash, and a dash turns everything on", () => {
  const choice = choose(edited(TWO));
  const lab = group(choice, "lab");
  toggleRow(choice, "lab", 0);
  assert.deepEqual([groupTick(lab), groupValue(lab)], ["mixed", "1 of 2 changed"]);
  toggleGroup(choice, "lab");
  assert.deepEqual([groupTick(lab), groupValue(lab)], ["on", "2 changed"]);
  toggleGroup(choice, "lab");
  assert.deepEqual([groupTick(lab), groupValue(lab)], ["off", "2 changed"]);
  // A dimmed group can't be ticked.
  toggleGroup(choice, "border");
  toggleRest(choice, "border");
  assert.equal(groupTick(group(choice, "border")), "off");
});

test("the choice is a copy: later edits and ticks don't reach the edit", () => {
  const params = edited(TWO), border = { ...BORDER_ON };
  const before = structuredClone(params);
  const choice = choose(params, { border });
  set(params, "camera.lens_blur_um", 9);
  border.width = 0.1;
  assert.equal(choice.params.camera.lens_blur_um, 4);
  assert.equal(choice.border.width, 0.03);
  set(params, "camera.lens_blur_um", before.camera.lens_blur_um);
  assert.deepEqual(params, before);
});

test("groups are remembered, single ticks aren't", () => {
  const fixture = edited(TWO);
  const first = choose(fixture, { border: BORDER_ON });
  assert.deepEqual(rememberedGroups(first), ["film", "lab", "scan", "white_balance", "vignette"], "all but Prep and Border at first");
  setAll(first, false);
  toggleGroup(first, "lab");
  toggleRow(first, "lab", 0);
  toggleRow(first, "film", 1);
  toggleGroup(first, "prep");
  toggleGroup(first, "border");
  const remembered = rememberedGroups(first);
  assert.deepEqual(remembered, ["film", "lab", "prep", "border"], "a partly ticked group counts as on");
  const next = choose(fixture, { border: BORDER_ON, remembered: JSON.parse(JSON.stringify(remembered)) });
  for (const g of next.groups) assert.equal(groupTick(g), remembered.includes(g.id) ? "on" : "off", g.id);
  // Dimmed on another photograph, Prep and Border keep their tick.
  const plain = choose(edited(), { remembered });
  assert.deepEqual(rememberedGroups(plain), remembered);
  assert.equal(selectionOf(plain).prep, undefined);
  assert.equal(exportArguments(plain)[4], undefined);
  // Nothing was saved yet, or something else is stored.
  for (const stored of [null, undefined, "lab", 3]) {
    assert.deepEqual(rememberedGroups(choose(fixture, { remembered: stored })), ["film", "lab", "scan", "white_balance", "vignette"]);
  }
});

const BORDERS = STYLES.map((style) => ({
  enabled: true, style: style.id, export: false, instagram: true,
  width: 0.05, filmWidth: 0.02, line: 0.006, color: "#123456", lineColor: "#abcdef",
}));

test("borders convert both ways in all four styles", () => {
  assert.deepEqual(BORDERS.map((b) => b.style), ["solid", "film", "keyline", "35mm"]);
  for (const border of BORDERS) {
    const file = borderToFile(border);
    assert.deepEqual(file, { ...border, style: border.style === "solid" ? "white" : border.style });
    assert.deepEqual(borderFromFile(file), border);
  }
  assert.deepEqual(BORDERS.map(borderSummary), ["Solid, #123456, 5%", "Film, 2%", "Keyline, #123456, 5%", "35mm"]);
  assert.equal(borderSummary(BORDER_ON), "Solid, white, 3%");
});

// ---- Through the exporter and importer --------------------------------------

const save = (choice) => engine.exportPreset(...exportArguments(choice));
const load = (text, params, film = HP5, paper = "ilford_mgrc_deluxe_grade2") => engine.importPreset(text, JSON.stringify(params), film, paper);

// Another photograph: other values everywhere TWO has one, and some besides.
const OTHER = {
  "camera.lens_blur_um": 9, "enlarger.print_exposure": 0.7, "camera.exposure_compensation_ev": 1,
  "scanner.lens_blur": 2, "camera.auto_exposure_method": "median", "io.raw_white_balance.mode": "tungsten",
  "prep.highlights": 30, "prep.saturation": -30, "prep.contrast": 15, "vignette.amount": 40, "vignette.feather": 20,
};

test("ticked settings arrive and unticked ones stay the other photograph's", async () => {
  const choice = choose(edited(TWO), { border: BORDER_ON });
  setAll(choice, true);
  toggleRow(choice, "film", 1); // paper
  toggleRow(choice, "lab", 0); // lens blur
  toggleRow(choice, "scan", 1); // CAT16, after the scanner's lens blur
  toggleRow(choice, "prep", 1); // saturation
  toggleRest(choice, "prep"); // only Highlights
  const text = await save(choice);
  assert.deepEqual(JSON.parse(text).negs_includes.lab, { except: ["camera.lens_blur_um"] });
  const other = edited(OTHER);
  const r = await load(text, other);
  const p = JSON.parse(r.params);
  assert.equal(r.film, PORTRA);
  assert.equal(r.paper, "ilford_mgrc_deluxe_grade2", "the paper wasn't ticked");
  assert.equal(p.camera.lens_blur_um, 9, "unticked");
  assert.ok(Math.abs(p.enlarger.print_exposure - 1.2) < 1e-6, "ticked");
  assert.equal(p.camera.exposure_compensation_ev, 0, "everything else: the default");
  assert.equal(p.scanner.lens_blur, 0.5);
  assert.equal(p.settings.use_cat16, true, "unticked");
  assert.equal(p.camera.auto_exposure_method, "matrix");
  assert.equal(p.io.raw_white_balance.mode, "daylight");
  assert.equal(p.prep.highlights, -20);
  assert.equal(p.prep.saturation, -30, "unticked");
  assert.equal(p.prep.contrast, 15, "not everything else");
  assert.equal(p.vignette.amount, -30);
  assert.equal(p.vignette.feather, 70);
  assert.ok(r.takes.includes("enlarger.print_exposure") && !r.takes.includes("camera.lens_blur_um"));
  assert.deepEqual(JSON.parse(r.includes).lab, { except: ["camera.lens_blur_um"] });
  assert.deepEqual(borderFromFile(JSON.parse(r.border)), BORDER_ON);
});

test("a single setting, and a lab scanner with the paper", async () => {
  const choice = choose(edited({ ...TWO, "lab_scan.active": true, "lab_scan.scanner": "noritsu" }));
  setAll(choice, false);
  toggleRow(choice, "lab", 1);
  const one = await load(await save(choice), edited(OTHER));
  assert.deepEqual(one.takes, ["enlarger.print_exposure"]);
  assert.equal(one.film, HP5);
  assert.equal(JSON.parse(one.params).camera.lens_blur_um, 9);
  assert.equal(JSON.parse(one.params).lab_scan.active, false);
  toggleGroup(choice, "film");
  const scanned = JSON.parse((await load(await save(choice), edited(OTHER))).params);
  assert.deepEqual([scanned.lab_scan.active, scanned.lab_scan.scanner], [true, "noritsu"]);
});

test("values a film's presets fill go to another film only when changed", async () => {
  // As an imported preset leaves the edit: every stock value written out.
  const imported = JSON.parse((await load(await engine.exportPreset(PORTRA, ENDURA, JSON.stringify(edited())), edited())).params);
  assert.ok(imported.film_render.dir_couplers.gamma_samelayer_rgb);
  assert.deepEqual(rows(imported), [], "nor do widened f32 defaults count");
  const choice = choose(imported);
  toggleRow(choice, "film", 0);
  const p = JSON.parse((await load(await save(choice), edited())).params);
  assert.equal(p.film_render.dir_couplers.gamma_samelayer_rgb, null);
  assert.equal(p.film_render.halation.halation_strength, null);
  assert.equal(p.film_render.grain.rms_granularity, null);
});

test("borders cross the exporter in all four styles", async () => {
  for (const border of BORDERS) {
    const choice = choose(edited(), { border });
    setAll(choice, false);
    toggleGroup(choice, "border");
    const r = await load(await save(choice), edited(OTHER));
    assert.deepEqual(borderFromFile(JSON.parse(r.border)), border, border.style);
    assert.deepEqual(r.takes, []);
    assert.equal(JSON.parse(r.params).camera.lens_blur_um, 9);
  }
});

test("a file without the key is written and applies as before", async () => {
  const params = edited(TWO);
  const text = await engine.exportPreset(PORTRA, ENDURA, JSON.stringify(params));
  assert.equal(JSON.parse(text).negs_includes, undefined);
  const other = edited(OTHER);
  const r = await load(text, other);
  assert.equal(r.includes, undefined);
  assert.equal(r.border, undefined);
  assert.deepEqual([r.film, r.paper], [PORTRA, ENDURA], "its own stocks");
  const p = JSON.parse(r.params);
  assert.equal(p.camera.lens_blur_um, 4);
  assert.equal(p.camera.exposure_compensation_ev, 0);
  assert.equal(p.settings.use_cat16, false);
  assert.equal(p.prep.highlights, 30, "a file without Prep keeps the photograph's");
  // Without the edit's stocks, as the engine was called before.
  const bare = await engine.importPreset(text, JSON.stringify(other));
  assert.deepEqual([bare.film, bare.paper, bare.params], [r.film, r.paper, r.params]);
});

const OTHER_STRINGS = {
  "io.raw_white_balance.mode": "custom", "camera.auto_exposure_method": "matrix", "camera.color_filter": "hoya_y2",
  "camera.diffusion_filter.filter_family": "cinebloom", "enlarger.diffusion_filter.filter_family": "cinebloom",
  "enlarger.illuminant": "D65", "lab_scan.scanner": "noritsu", "lab_scan.auto": "color",
  "io.input_gamut_compress.algorithm": "off", "io.input_gamut_compress.boundary": "locus", "io.input_gamut_compress.center": "reference",
  "io.output_gamut_compress.algorithm": "aces_rgc", "settings.rgb_to_raw_method": "mallett2019",
};

// A value other than `value`, that the setting at `path` can hold.
function another(path, value) {
  if (typeof value === "boolean") return !value;
  if (typeof value === "number") return value + (path.endsWith("halation_n_bounces") ? 1 : 0.25);
  if (typeof value === "string") {
    assert.ok(path in OTHER_STRINGS, `${path}: name another value`);
    return OTHER_STRINGS[path];
  }
  // Unset, and the film has no value of its own.
  if (path === "lab_scan.tuning.sat_in_film") return false;
  if (path.endsWith("_tint")) return [0.1, 0, -0.1];
  if (path.startsWith("lab_scan.")) return 0.5;
  assert.ok(path.endsWith("development_time"), `${path}: name a value`);
  return 9.25;
}

// Whenever the file saved with everything ticked changes, the sheet has a row
// for it, and it has none that saves nothing. Settings no file holds aren't in
// the engine's groups, and get no row.
test("every setting a preset saves has a row", async () => {
  const under = (path, prefix) => path === prefix || path.startsWith(`${prefix}.`);
  const save = async (params, film) => {
    const choice = choose(params, { film });
    setAll(choice, true);
    return { choice, text: await engine.exportPreset(...exportArguments(choice)) };
  };
  const photographs = [
    // No lab scanner and no vignette, then both.
    [PORTRA, {}],
    [PORTRA, { "lab_scan.active": true, "vignette.amount": -30 }],
    [HP5, { "lab_scan.active": true }],
    [PORTRA, { "workflow.route": "input > convert-film > print > scan" }],
  ];
  // The groups' settings, and whatever else a preset doesn't keep.
  const settings = catalog.preset_groups.flatMap(({ id, paths }) => paths.map((path) => ({ id, path })));
  const grouped = new Set(settings.map((s) => s.path));
  const leaves = (value, path) => (value !== null && typeof value === "object" && !Array.isArray(value)
    ? Object.entries(value).flatMap(([key, v]) => leaves(v, path ? `${path}.${key}` : key))
    : [path]);
  for (const path of leaves(catalog.defaults, "")) {
    if (!grouped.has(path) && !catalog.preset_kept.some((kept) => under(path, kept))) settings.push({ id: null, path });
  }
  assert.ok(settings.length > grouped.size, "no setting outside the groups is checked");
  const unseen = [], nothing = [];
  let checked = 0;
  for (const [film, base] of photographs) {
    const start = edited(base);
    const plain = (await save(start, film)).text;
    for (const { id, path } of settings) {
      const [root, module, field] = path.split(".");
      const current = get(start, path) ?? (root === "film_render" ? stockOf(film)[module]?.[field] ?? null : null);
      // Each element of an array on its own.
      const changes = Array.isArray(current)
        ? current.map((v, i) => [`${path}.${i}`, current.with(i, another(path, v))])
        : [[path, another(path, current)]];
      for (const [changed, value] of changes) {
        const params = structuredClone(start);
        set(params, path, value);
        const { choice, text } = await save(params, film);
        // The film and paper group has its two rows always.
        const paper = id === "paper";
        const listed = paper || choice.groups.some((g) => g.rows.some((r) => r.entry && (under(changed, r.entry) || under(r.entry, changed))));
        const what = `${changed} on ${film} with ${JSON.stringify(base)}`;
        if (text !== plain && !listed) unseen.push(what);
        else if (text === plain && listed && !paper) nothing.push(what);
        checked++;
      }
    }
  }
  assert.deepEqual(unseen, [], "saved without a row");
  assert.deepEqual(nothing, [], "a row that saves nothing");
  assert.ok(checked > 700, `${checked} changes`);
});
