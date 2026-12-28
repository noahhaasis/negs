// The lab scanner in the page: each scanner on a colour negative, a B&W film
// and a slide, Raw negative and back to a paper; every control changes the
// picture and resets; a preset brings a tuned scanner back as it was; the
// settled preview and the scanner's tile agree.
//   node web/serve.mjs &
//   node web/cdp.mjs 'http://localhost:8137/?lang=en' web/checks/lab-scan.js 6000
// `failures` is empty when all is well.
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const out = { failures: [] };
const check = (ok, what) => { if (!ok) out.failures.push(what); };
const g = (path) => path.split(".").reduce((o, k) => o?.[k], negs.state().params) ?? null;
const idle = () => negs.idle() && !negs.match().pending && !negs.match().solving;
// Waits out the change just made: a settled render of the edit as it is.
const settle = async () => {
  await wait(120);
  for (let i = 0; i < 1200 && !(idle() && negs.renders.at(-1)?.interactive === false); i++) await wait(25);
  await wait(60);
};
const choose = async (id, value) => {
  const select = document.getElementById(id);
  select.value = value;
  select.dispatchEvent(new Event("change"));
  await settle();
};
const picture = async (side = 480) => {
  const r = await negs.read(side);
  return { backend: r.backend, stages: r.stages, width: r.width, height: r.height, rgba: new Uint8Array(r.rgba) };
};
const mean = (p) => {
  const sum = [0, 0, 0];
  for (let i = 0; i < p.rgba.length; i += 4) for (let c = 0; c < 3; c++) sum[c] += p.rgba[i + c];
  return sum.map((s) => Math.round((s / (p.rgba.length / 4)) * 100) / 100);
};
const difference = (a, b) => {
  let max = 0, sum = 0;
  for (let i = 0; i < a.rgba.length; i++) {
    if (i % 4 === 3) continue;
    const d = Math.abs(a.rgba[i] - b.rgba[i]);
    max = Math.max(max, d);
    sum += d;
  }
  return { max, mean: Math.round((sum / (a.rgba.length * 0.75)) * 1000) / 1000 };
};
const entry = (id) => `negs.scanner.${id}`;
const row = (path) => document.querySelector(`[data-tutorial-path="${path}"]`);
const section = () => [...document.querySelectorAll("fieldset.section")].find((f) => f.querySelector("h2").textContent === "Lab Scanner");

for (let i = 0; i < 400 && !globalThis.negs?.renders; i++) await wait(50);
await negs.open("/sample/DSC_6008.dng");
await negs.whenDeveloped();
await settle();
out.engine = document.getElementById("engine-info").textContent;

// Every scanner on every kind of film, and what the list and the sections say.
const films = { negative: "kodak_portra_400", bw: "ilford_hp5_plus", slide: "fujifilm_velvia_50" };
out.films = {};
for (const [kind, film] of Object.entries(films)) {
  negs.start(film);
  await settle();
  const before = await picture();
  const rows = (out.films[kind] = { paper: { mean: mean(before) } });
  const seen = [before];
  for (const id of ["frontier", "noritsu", "neutral"]) {
    await choose("paper", entry(id));
    const p = await picture();
    rows[id] = { mean: mean(p), backend: p.backend, stages: p.stages };
    check(g("lab_scan.active") === true && g("lab_scan.scanner") === id, `${kind}: ${id} not chosen`);
    check(/gpu/i.test(p.backend), `${kind}: ${id} rendered on ${p.backend}`);
    for (const other of seen) check(difference(p, other).max > 2, `${kind}: ${id} looks like another output`);
    seen.push(p);
  }
  check(!section().classList.contains("tucked"), `${kind}: no Lab Scanner section`);
  const raw = !!document.querySelector(`#paper option[value="${entry("raw")}"]`);
  check(raw === (kind !== "slide"), `${kind}: Raw negative listed ${raw}`);
  if (kind !== "slide") {
    await choose("paper", entry("raw"));
    check(g("io.scan_film") === true && g("lab_scan.active") === false, `${kind}: Raw negative not chosen`);
    check(section().classList.contains("tucked"), `${kind}: Lab Scanner section on Raw negative`);
    rows.raw = { mean: mean(await picture()) };
  }
  await choose("paper", "kodak_portra_endura");
  check(g("lab_scan.active") === false && g("io.scan_film") === false, `${kind}: a paper doesn't print`);
  if (kind === "negative") check(difference(await picture(), before).max <= 1, "back on paper differs from before");
}

// Every control of the section changes the picture, and resets.
negs.start(films.negative);
await settle();
await choose("paper", entry("noritsu"));
const tries = {
  "lab_scan.auto": "color",
  "lab_scan.keys.c": 8, "lab_scan.keys.m": 8, "lab_scan.keys.y": 8, "lab_scan.keys.d": 6,
  "lab_scan.contrast": 3, "lab_scan.midtone_contrast": 4, "lab_scan.hypertone": 0.9,
  "lab_scan.highlights": -3, "lab_scan.shadows": 3,
  "lab_scan.tuning.gamma": 1.7, "lab_scan.tuning.shoulder": 1, "lab_scan.tuning.toe": 4,
  "lab_scan.tuning.saturation": 1.6, "lab_scan.tuning.shadow_desat": 1, "lab_scan.tuning.highlight_desat": 1,
  "lab_scan.tuning.white": 0.9, "lab_scan.tuning.black": 0.03,
  // On a saturation above 1 (Noritsu's is 1.1).
  "lab_scan.tuning.sat_damping": 1, "lab_scan.tuning.skin_protect": 0, "lab_scan.tuning.blue_protect": 1,
};
out.controls = {};
for (const [path, value] of Object.entries(tries)) {
  const before = await picture();
  const input = row(path).querySelector("input[type=range], select");
  check(!input.disabled, `${path}: disabled`);
  input.value = value;
  if (input.tagName === "SELECT") input.dispatchEvent(new Event("change"));
  else { input.dispatchEvent(new Event("input")); input.dispatchEvent(new Event("change")); }
  await settle();
  const d = difference(await picture(), before);
  out.controls[path] = d;
  check(d.max > 0, `${path}: the picture didn't change`);
  row(path).querySelector(".reset").click();
  await settle();
  check(difference(await picture(), before).max <= 1, `${path}: reset doesn't restore`);
}
check(g("lab_scan.hypertone") === null && g("lab_scan.tuning.gamma") === null, "reset leaves nullable settings written");

// Vibrance damping and the protections are off without a saturation above 1,
// colour-only settings hidden on B&W.
await choose("paper", entry("neutral"));
check(row("lab_scan.tuning.sat_damping").querySelector("input").disabled, "damping enabled at saturation 1");
negs.start(films.bw);
await settle();
await choose("paper", entry("frontier"));
check(row("lab_scan.tuning.saturation").hidden && row("lab_scan.tuning.blue_protect").hidden, "colour-only settings show on B&W");
check(!row("lab_scan.tuning.gamma").hidden, "gamma hidden on B&W");

// What's skipped while a scanner is on.
negs.start(films.negative);
await settle();
await choose("paper", entry("frontier"));
const print = [...document.querySelectorAll("fieldset.section")].find((f) => f.querySelector("h2").textContent === "Print");
const base = [...document.querySelectorAll("details")].find((d) => d.querySelector("summary span").textContent === "Film Base");
check(print.disabled && !print.querySelector(".footer").hidden, "Print not disabled");
check(base.querySelector("fieldset").disabled && base.querySelector("summary .switch").disabled && base.classList.contains("skipped"), "Film Base not skipped");
check(document.getElementById("paper-time-row").hidden, "print development shown");

// A preset brings a tuned scanner back.
const tune = { "lab_scan.keys.c": 3, "lab_scan.contrast": 2, "lab_scan.tuning.gamma": 1.5, "lab_scan.hypertone": 0.6, "lab_scan.auto": "density" };
await choose("paper", entry("noritsu"));
for (const [path, value] of Object.entries(tune)) negs.edit(path, value);
await settle();
check(document.querySelector("#paper option:checked").textContent === "Noritsu, tuned", `menu says ${document.querySelector("#paper option:checked").textContent}`);
const saved = structuredClone(negs.state().params.lab_scan);
// Saved through Export preset…, as the menu does.
let file = null;
const click = HTMLAnchorElement.prototype.click;
HTMLAnchorElement.prototype.click = function () { if (this.download.endsWith(".json")) file = fetch(this.href).then((r) => r.text()); else click.call(this); };
document.getElementById("export-preset").click();
const download = document.getElementById("download-preset");
for (let i = 0; i < 400 && download.disabled; i++) await wait(50);
download.click();
for (let i = 0; i < 100 && !file; i++) await wait(50);
HTMLAnchorElement.prototype.click = click;
const preset = await file;
document.querySelector("dialog[open]")?.close();
document.getElementById("reset").click();
await settle();
check(g("lab_scan.active") === false, "Reset leaves the scanner on");
await negs.applyPreset(preset, "lab");
await settle();
out.roundTrip = { saved, loaded: negs.state().params.lab_scan };
const same = (a, b) => (typeof a === "number" ? Math.abs(a - b) < 1e-6
  : a && typeof a === "object" ? Object.keys({ ...a, ...b }).every((k) => same(a[k] ?? null, b?.[k] ?? null)) : a === b);
check(same(saved, negs.state().params.lab_scan), "preset round trip changed lab_scan");

// The settled preview and the scanner's tile are the same picture.
const tile = async (id) => {
  const button = document.querySelector(`#paper-row + .stock-fold .stock-tile[data-id="${id === "paper" ? "kodak_portra_endura" : entry(id)}"]`);
  const fold = button.closest("details");
  if (!fold.open) {
    fold.open = true;
    await wait(100); // the fold's toggle scrolls to the current stock
  }
  button.scrollIntoView({ block: "center" });
  for (let i = 0; i < 1200; i++) {
    const p = negs.previews();
    if (!p.previewing && p.onScreen && p.current + p.failed === p.onScreen && !button.matches(".blank, .stale")) break;
    await wait(50);
  }
  if (button.matches(".blank, .stale")) check(false, `${id}: its tile wasn't painted ${JSON.stringify({ class: button.className, previews: negs.previews(), top: button.getBoundingClientRect().top, open: button.closest("details").open, hidden: button.closest(".stock-fold").hidden }, (k, v) => (k === "stats" || k === "outdated" ? undefined : v))}`);
  return button.querySelector("canvas");
};
out.tiles = {};
// The fold opens on the current paper, under the scanners.
await choose("paper", "kodak_portra_endura");
{
  const fold = document.querySelector("#paper-row + .stock-fold");
  fold.open = true;
  await wait(300);
  const box = fold.querySelector(".stock-scroll").getBoundingClientRect();
  const at = fold.querySelector('.stock-tile[data-id="kodak_portra_endura"]').getBoundingClientRect();
  check(at.top >= box.top - 1 && at.bottom <= box.bottom + 1, `the paper list opened away from the paper: ${at.top}-${at.bottom} in ${box.top}-${box.bottom}`);
  fold.open = false;
  await wait(100);
}
// A paper's tile too: how far any tile is from the preview.
for (const id of ["paper", "frontier", "noritsu", "neutral"]) {
  await choose("paper", id === "paper" ? "kodak_portra_endura" : entry(id));
  const canvas = await tile(id);
  const painted = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height);
  const settled = await negs.read(Math.max(canvas.width, canvas.height));
  const scaled = new OffscreenCanvas(canvas.width, canvas.height).getContext("2d");
  const full = new OffscreenCanvas(settled.width, settled.height);
  full.getContext("2d").putImageData(new ImageData(new Uint8ClampedArray(settled.rgba), settled.width, settled.height), 0, 0);
  scaled.drawImage(full, 0, 0, canvas.width, canvas.height);
  const a = { rgba: painted.data }, b = { rgba: scaled.getImageData(0, 0, canvas.width, canvas.height).data };
  out.tiles[id] = { size: `${canvas.width}x${canvas.height}`, tile: mean(a), preview: mean(b), ...difference(a, b) };
  check(mean(a).every((m, c) => Math.abs(m - mean(b)[c]) < 3), `${id}: the tile and the preview differ`);
}
check(!document.querySelector(`.stock-tile[data-id="${entry("raw")}"]`).closest(".stock-cell").hidden, "no Raw negative tile");
check(!document.querySelector(`.stock-tile[data-id="${entry("frontier")}"]`).closest(".stock-cell").querySelector(".stock-star"), "a scanner has a star");
negs.start(films.slide);
await settle();
check(document.querySelector(`.stock-tile[data-id="${entry("raw")}"]`).closest(".stock-cell").hidden, "a slide offers a raw negative tile");
check(document.querySelector("#paper-row + .stock-fold .stock-current").textContent === "Direct slide scan", "a direct slide scan isn't named");
return out;
