// node --test web/checks/lab-scan.test.mjs
// The lab scanner's rules (web/lab-scan.js): desktop's choosing
// (crates/negs-app/src/state.rs), what the paper list offers, and the Lab
// Scanner section's controls.
import test from "node:test";
import assert from "node:assert/strict";
import * as LabScan from "../lab-scan.js";
import { SECTIONS } from "../controls.js";

const NEGATIVE = { id: "kodak_portra_400", positive: false, bw: false,
  lab_scan: { frontier: { hypertone: 0.35, saturation: 1 }, noritsu: { hypertone: 0.15, saturation: 1.1 }, neutral: { hypertone: 0, saturation: 1 } } };
const SLIDE = { id: "fujifilm_velvia_50", positive: true, bw: false, lab_scan: {} };
const edit = (params = {}) => ({ paper: "kodak_portra_endura", params: { io: { scan_film: false }, lab_scan: { active: false, scanner: "frontier", tuning: { gamma: null } }, ...params } });
const chosen = (e, id) => { LabScan.chooseEntry(id, e.params); return e; };

test("the list offers Raw negative for every film but a slide", () => {
  const ids = (film) => LabScan.entries(film).map((e) => e.id);
  assert.deepEqual(ids(NEGATIVE), ["negs.scanner.frontier", "negs.scanner.noritsu", "negs.scanner.neutral", "negs.scanner.raw"]);
  assert.deepEqual(ids(SLIDE), ["negs.scanner.frontier", "negs.scanner.noritsu", "negs.scanner.neutral"]);
  assert.deepEqual(LabScan.entries(NEGATIVE).map((e) => e.name), ["Frontier", "Noritsu", "Neutral", "Raw negative"]);
});

test("a scanner is chosen over the paper, which is remembered", () => {
  const e = chosen(edit(), LabScan.scannerEntry("noritsu"));
  assert.equal(e.params.lab_scan.active, true);
  assert.equal(e.params.lab_scan.scanner, "noritsu");
  assert.equal(e.paper, "kodak_portra_endura");
  assert.equal(LabScan.selectedEntry(e, NEGATIVE), "negs.scanner.noritsu");
  LabScan.printOnPaper(e.params);
  assert.equal(e.params.lab_scan.active, false);
  assert.equal(e.params.lab_scan.scanner, "noritsu");
  assert.equal(LabScan.selectedEntry(e, NEGATIVE), "kodak_portra_endura");
});

test("Raw negative scans the film without a scanner", () => {
  const e = chosen(chosen(edit(), LabScan.scannerEntry("frontier")), LabScan.RAW_NEGATIVE);
  assert.equal(e.params.lab_scan.active, false);
  assert.equal(e.params.io.scan_film, true);
  assert.equal(LabScan.selectedEntry(e, NEGATIVE), LabScan.RAW_NEGATIVE);
});

test("a paper always prints, a slide too; a slide scanned directly is none of them", () => {
  const e = edit({ io: { scan_film: true } });
  assert.equal(LabScan.selectedEntry(e, SLIDE), null);
  LabScan.printOnPaper(e.params);
  assert.equal(e.params.io.scan_film, false);
  assert.equal(e.params.lab_scan.active, false);
  assert.equal(LabScan.selectedEntry(e, SLIDE), "kodak_portra_endura");
});

test("a scanner stays selected over a direct scan", () => {
  const e = edit({ io: { scan_film: true }, lab_scan: { active: true, scanner: "neutral" } });
  assert.equal(LabScan.selectedEntry(e, SLIDE), "negs.scanner.neutral");
});

test("the heading says a tuned scanner is", () => {
  assert.equal(LabScan.scannerLabel(edit().params), "Frontier");
  const tuned = edit({ lab_scan: { active: true, scanner: "noritsu", tuning: { gamma: null, shadow_tint: [0, 0, 0.1] } } });
  assert.equal(LabScan.scannerLabel(tuned.params), "Noritsu, tuned");
  // A key is not tuning.
  assert.equal(LabScan.tuned({ lab_scan: { keys: { c: 2 }, tuning: { gamma: null } } }), false);
});

test("a scanner's Auto balance, on, sets the brightness", () => {
  const at = (active, auto) => LabScan.autoBalanced({ lab_scan: { active, auto } });
  assert.equal(at(false, "color"), false, "printed on paper");
  assert.equal(at(true, "off"), false);
  assert.equal(at(true, "density"), true);
  assert.equal(at(true, "color"), true);
});

test("an unset setting shows the chosen scanner's value for the film", () => {
  const at = (scanner) => ({ lab_scan: { active: true, scanner } });
  assert.equal(LabScan.lookDefault(NEGATIVE, at("frontier"), "hypertone"), 0.35);
  assert.equal(LabScan.lookDefault(NEGATIVE, at("noritsu"), "hypertone"), 0.15);
  assert.equal(LabScan.lookDefault(undefined, at("noritsu"), "hypertone"), null);
});

test("vibrance damping and the protections need a saturation above 1", () => {
  const at = (scanner, saturation = null) => ({ lab_scan: { scanner, tuning: { saturation } } });
  assert.equal(LabScan.saturationBoosted(NEGATIVE, at("frontier")), false);
  assert.equal(LabScan.saturationBoosted(NEGATIVE, at("noritsu")), true);
  assert.equal(LabScan.saturationBoosted(NEGATIVE, at("frontier", 1.2)), true);
  assert.equal(LabScan.saturationBoosted(NEGATIVE, at("noritsu", 0.8)), false);
});

test("the LUT names the scanner", () => {
  const name = (params) => LabScan.lutName("film", "paper", params);
  assert.equal(name({ lab_scan: { active: false }, io: {} }), "film_paper.cube");
  assert.equal(name({ lab_scan: { active: false }, io: { scan_film: true } }), "film_direct_scan.cube");
  assert.equal(name({ lab_scan: { active: true, scanner: "noritsu" }, io: { scan_film: true } }), "film_noritsu.cube");
});

test("the Lab Scanner section has desktop's controls, ranges and steps", () => {
  const section = SECTIONS.find((s) => s.labScan);
  assert.equal(section.title, "Lab Scanner");
  assert.equal(SECTIONS.indexOf(section) + 1, SECTIONS.findIndex((s) => s.title === "Scan & Color"), "first in Scan");
  const rows = [...section.controls, ...section.groups.flatMap((g) => g.controls)];
  const by = Object.fromEntries(rows.map((c) => [c.path, c]));
  const range = (path) => [by[path].min, by[path].max, by[path].step];
  for (const lane of "cmyd") assert.deepEqual(range(`lab_scan.keys.${lane}`), [-24, 24, 1]);
  for (const path of ["contrast", "midtone_contrast"]) assert.deepEqual(range(`lab_scan.${path}`), [-5, 5, 1]);
  for (const path of ["highlights", "shadows"]) assert.deepEqual(range(`lab_scan.${path}`), [-4, 4, 1]);
  assert.deepEqual(range("lab_scan.hypertone"), [0, 1, 0.01]);
  // desktop's LAB_TUNING_SLIDERS (state.rs), in order, colour-only ones marked.
  const tuning = section.groups[0].controls.filter((c) => c.path.startsWith("lab_scan.tuning."));
  assert.deepEqual(tuning.map((c) => [c.path.split(".").at(-1), c.min, c.max, c.step, !!c.colorOnly, !!c.needsSaturation]), [
    ["gamma", 0.6, 2.2, 0.02, false, false], ["shoulder", 0.8, 5, 0.05, false, false], ["toe", 0.8, 5, 0.05, false, false],
    ["saturation", 0, 2, 0.02, true, false], ["sat_damping", 0, 1, 0.02, true, true], ["skin_protect", 0, 1, 0.02, true, true],
    ["blue_protect", 0, 1, 0.02, true, true], ["shadow_desat", 0, 1, 0.02, true, false], ["highlight_desat", 0, 1, 0.02, true, false],
    ["white", 0.85, 0.999, 0.005, false, false], ["black", 0.0005, 0.04, 0.0005, false, false],
  ]);
  // Null until changed: each shows the scanner's own value from the catalog.
  for (const c of [by["lab_scan.hypertone"], ...tuning]) assert.equal(c.look, c.path.split(".").at(-1));
});
