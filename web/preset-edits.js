// Choosing what a preset saves (docs/presets-design.md, "Choosing what a preset
// saves"): the photograph's changed settings in the engine's groups, the
// ticks, and the selection and border the exporter takes. Desktop's rules and
// titles (crates/negs-app/src/preset_sheet.rs and edits.rs), with no page, so
// Node can test it. The groups and their params paths are the catalog's
// (`preset_groups`, `preset_joined`, `preset_not_from_negative`).
//
// A setting with no control here (the lab scanner and its settings, CAT16,
// anything else a preset file set) is a row marked `hidden`, so that
// "Everything else, at its default" never saves it unseen. One that does
// nothing on this photograph has no row: the exporter saves its default.
import { PREP_SECTIONS, SECTIONS, OUTPUT_SECTIONS, COLOR_FILTERS, formatValue, optionTitle } from "./controls.js";
import { DEFAULT_BORDER, STYLES } from "./border.js";
import { tr } from "./i18n.mjs";

// Controls whose setting no preset carries. Every other setting with a control
// has a group in the catalog.
export const NEVER_OFFERED = [
  "prep.exposure_ev",
  "io.lens_correction.enabled",
  "camera.full_spectrum.active",
  "camera.full_spectrum.source",
  "camera.full_spectrum.filter",
  "camera.full_spectrum.receiver",
  "camera.full_spectrum.channel_swap",
  "camera.full_spectrum.ir_white_balance",
  "camera.full_spectrum.ir_focus_shift_um",
  "camera.full_spectrum.wood_effect",
  "camera.full_spectrum.sky_ir_darkening",
  "camera.full_spectrum.uv_melanin_contrast",
];

export const GROUP_IDS = ["film", "lab", "scan", "white_balance", "prep", "vignette", "border"];

export function groupTitle(id) {
  return {
    film: tr("Film and paper"), lab: tr("Lab"), scan: tr("Scan"), white_balance: tr("White balance and metering"),
    prep: tr("Prep tone, color and detail"), vignette: tr("Vignette"), border: tr("Border"),
  }[id];
}

// Whether a group ends in "Everything else, at its default".
export const hasRest = (id) => id !== "film" && id !== "border";

// ---- Values ----------------------------------------------------------------

// A scanned negative's route (spektrafilm_core params::ROUTE_CONVERT_PRINT).
const NEGATIVE_ROUTE = "input > convert-film > print > scan";
const WHITE_BALANCE = "io.raw_white_balance";
const FILM_DEVELOPMENT = "film_render.development_time";
const PRINT_DEVELOPMENT = "print_render.development_time";

const get = (object, path) => path.split(".").reduce((o, k) => o?.[k], object) ?? null;
const under = (path, prefix) => path === prefix || path.startsWith(`${prefix}.`);
const parentOf = (path) => path.slice(0, path.lastIndexOf("."));
const lastOf = (path) => path.slice(path.lastIndexOf(".") + 1);

// Equal but for how an f32 is written: the catalog's defaults are widened
// (0.009999999776482582), an imported preset's values aren't (0.01).
function same(a, b) {
  if (typeof a === "number" && typeof b === "number") return Math.abs(a - b) <= 1e-6 * Math.max(1, Math.abs(b));
  if (Array.isArray(a) && Array.isArray(b)) return a.length === b.length && a.every((v, i) => same(v, b[i]));
  return JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
}

// The lab scanner's tunings that act on colour film alone.
const LAB_COLOR_ONLY = ["saturation", "sat_damping", "skin_protect", "blue_protect", "shadow_desat", "highlight_desat",
  "sat_in_film", "shadow_tint", "midtone_tint", "highlight_tint"].map((name) => `lab_scan.tuning.${name}`);
const VIGNETTE_SHAPE = ["vignette.midpoint", "vignette.roundness", "vignette.feather"];

// Whether the vignette is too weak to render, judged in f32 as the engine does
// (spektrafilm_io::vignette::VignetteParams::is_identity).
const vignetteOff = (params) => Math.abs(Math.fround(get(params, "vignette.amount") ?? 0)) < Math.fround(1e-6);

// Whether the setting does nothing to this photograph, as the exporter judges
// it (spektrafilm_core::preset_selection `without_effect`).
function withoutEffect(path, params, stock) {
  const is = (prefix) => under(path, prefix);
  if (under(path, "lab_scan")) {
    const chosenWithThePaper = ["lab_scan.active", "lab_scan.scanner"].some(is);
    return (!get(params, "lab_scan.active") && !chosenWithThePaper) || (!!stock?.bw && LAB_COLOR_ONLY.some(is));
  }
  return vignetteOff(params) && VIGNETTE_SHAPE.some(is);
}

// The params with each value that the film's or paper's presets fill back to
// null where it is the stock's own: an imported preset writes them all out,
// and the web shows such a value as unchanged (app.js setStock). Saved so,
// another stock takes its own.
function atStockNull(catalog, film, paper, params) {
  const out = structuredClone(params);
  for (const path of catalog.nullable_paths) {
    const [root, module, field, more] = path.split(".");
    if (root !== "film_render" || !field || more !== undefined) continue;
    const value = out.film_render?.[module]?.[field];
    if (value != null && same(value, film?.[module]?.[field] ?? null)) out.film_render[module][field] = null;
  }
  for (const [path, stock] of [[FILM_DEVELOPMENT, film], [PRINT_DEVELOPMENT, paper]]) {
    const [root, field] = path.split(".");
    const value = out[root]?.[field];
    if (value != null && same(value, stock?.default_development_time ?? null)) out[root][field] = null;
  }
  return out;
}

const signed = (value, step, low) => (low < 0 && value > 0 && formatValue(value, step) !== "0" ? "+" : "") + formatValue(value, step);
const onOff = (on) => (on ? tr("On") : tr("Off"));
const minutes = (value) => tr("{n} min", { n: Number(value.toFixed(4)) });

// A value of a setting without a control.
function plain(value) {
  if (typeof value === "boolean") return onOff(value);
  if (typeof value === "number") return String(Number(value.toFixed(4)));
  if (typeof value === "string") return tr(optionTitle(value));
  // A null element is an infinite Langmuir knee.
  if (Array.isArray(value)) return value.map((v) => (v === null ? "∞" : plain(v))).join(" / ");
  return value === null ? tr("Off") : JSON.stringify(value);
}

function controlValue(control, value, catalog) {
  if (value === null) return tr("Off");
  switch (control.kind) {
    case "toggle": return onOff(value);
    case "choice": return tr(optionTitle(value));
    case "filters": {
      const name = control.filters?.[value]?.name ?? COLOR_FILTERS[value]?.name ?? catalog.color_filters?.find((f) => f.key === value)?.name;
      return name ? tr(name) : String(value);
    }
    default:
      if (control.path === "camera.film_format_mm") return `${formatValue(value, control.step)} mm`;
      return signed(value, control.step, control.min);
  }
}

// ---- Titles ----------------------------------------------------------------

// Desktop's names for the rows that aren't a module's control, and for the
// settings it names that this page has no control for.
function desktopTitle(path) {
  const grain = (title) => `${tr("Grain")} · ${title}`;
  return {
    "io.raw_white_balance": () => tr("White balance"),
    "camera.auto_exposure": () => tr("Auto exposure"),
    "camera.auto_exposure_method": () => tr("Metering"),
    "camera.exposure_compensation_ev": () => tr("Exposure compensation"),
    "camera.film_format_mm": () => tr("Film format"),
    "camera.lens_blur_um": () => tr("Lens blur (µm)"),
    "camera.color_filter": () => tr("Color filter"),
    [FILM_DEVELOPMENT]: () => tr("Film development"),
    [PRINT_DEVELOPMENT]: () => tr("Print development"),
    "film_render.grain.rms_granularity": () => grain(tr("Granularity")),
    "film_render.grain.density_min": () => grain(tr("Minimum density")),
    "film_render.grain.uniformity": () => grain(tr("Uniformity")),
    "film_render.grain.particle_scale_sublayers": () => grain(tr("Grain size")),
    "settings.use_cat16": () => `${tr("Color Management")} · ${tr("CAT16 adaptation")}`,
  }[path]?.();
}

// Desktop's lab scanner rows, in its order.
function labScanTitles() {
  return [
    ["lab_scan.keys.c", tr("Cyan key")], ["lab_scan.keys.m", tr("Magenta key")], ["lab_scan.keys.y", tr("Yellow key")],
    ["lab_scan.keys.d", tr("Density key")], ["lab_scan.contrast", tr("Contrast")], ["lab_scan.midtone_contrast", tr("Midtone contrast")],
    ["lab_scan.highlights", tr("Highlights")], ["lab_scan.shadows", tr("Shadows")], ["lab_scan.hypertone", tr("HyperTone")],
    ["lab_scan.auto", tr("Auto balance")], ["lab_scan.tuning.gamma", tr("Scanner gamma")], ["lab_scan.tuning.shoulder", tr("Scanner shoulder")],
    ["lab_scan.tuning.toe", tr("Scanner toe")], ["lab_scan.tuning.saturation", tr("Scanner saturation")],
    ["lab_scan.tuning.sat_damping", tr("Vibrance damping")], ["lab_scan.tuning.skin_protect", tr("Skin protection")],
    ["lab_scan.tuning.blue_protect", tr("Blue protection")], ["lab_scan.tuning.shadow_desat", tr("Shadow desat")],
    ["lab_scan.tuning.highlight_desat", tr("Highlight desat")], ["lab_scan.tuning.sat_in_film", tr("Film-stage saturation")],
    ["lab_scan.tuning.shadow_tint", tr("Shadow tint")], ["lab_scan.tuning.midtone_tint", tr("Midtone tint")],
    ["lab_scan.tuning.highlight_tint", tr("Highlight tint")], ["lab_scan.tuning.white", tr("Scanner white")],
    ["lab_scan.tuning.black", tr("Scanner black")],
  ];
}

const SCANNERS = { frontier: () => "Frontier", noritsu: () => "Noritsu", neutral: () => tr("Neutral") };
export const scannerName = (id) => (SCANNERS[id] ?? SCANNERS.frontier)();

// Desktop's last resort, the path's last part as words ("Boost ev"), after the
// name of the module it belongs to, as two modules can share it.
function fallbackTitle(path, modules) {
  const words = lastOf(path).replaceAll("_", " ").replace(/^./, (c) => c.toUpperCase());
  const parent = parentOf(path);
  const module = parent === "film_render.glare" ? tr("Film glare") : modules.get(parent);
  return module ? `${module} · ${words}` : words;
}

// ---- The changed settings --------------------------------------------------

// Every control with a setting, in the inspector's order, the development
// times where their pickers are: { path, title, control }.
function webControls() {
  const out = [], modules = new Map();
  const add = (control, group) => {
    if (!control.path) return;
    const title = group ? `${tr(group.title)} · ${tr(control.label)}` : tr(control.label);
    out.push({ path: control.path, title, control });
  };
  for (const section of [...PREP_SECTIONS, ...SECTIONS, ...OUTPUT_SECTIONS]) {
    if (section.title === "Film") out.push({ path: FILM_DEVELOPMENT });
    if (section.print) out.push({ path: PRINT_DEVELOPMENT });
    for (const control of section.controls ?? []) add(control, section.title === "Vignette" ? section : null);
    for (const group of section.groups ?? []) {
      if (group.enable) out.push({ path: group.enable, title: tr(group.title), control: { kind: "toggle", path: group.enable } });
      for (const control of group.controls) {
        add(control, group.colorFilter ? null : group);
        if (control.path && !group.colorFilter) modules.set(parentOf(control.path), tr(group.title));
      }
      // A gamut's other settings go by their algorithm's name.
      for (const control of group.controls) {
        if (control.path?.endsWith(".algorithm")) modules.set(parentOf(control.path), tr(control.label));
      }
    }
  }
  return { controls: out, modules };
}

// The params' changed settings a preset can carry, each in its group:
// { group, entry, paths, title, value, hidden }. `entry` is what the selection
// names it by (a params path, a `preset_joined` prefix or an array element),
// `paths` the params paths it stands for, `hidden` that no control here shows
// it. The film, the paper and what goes with the paper (Scan film directly,
// the lab scanner) have no row here.
export function changedSettings({ catalog, film, paper, params }) {
  const stock = stockOf(catalog, film, false);
  return rowsOf(catalog, stock, atStockNull(catalog, stock, stockOf(catalog, paper, true), params));
}

const stockOf = (catalog, id, paper) => catalog.profiles.find((p) => p.paper === paper && p.id === id);

function rowsOf(catalog, stock, params) {
  const { controls, modules } = webControls();
  const groups = catalog.preset_groups.map((g) => ({ id: g.id === "paper" ? "film" : g.id, paths: g.paths }));
  const carried = groups.flatMap((g) => g.paths);
  const negative = params.workflow?.route === NEGATIVE_ROUTE;
  // Whatever weight it has, a vignette that renders is a change.
  const changed = (path) => (path === "vignette.amount" ? !vignetteOff(params) : !same(get(params, path), get(catalog.defaults, path)));
  const value = (path, control) => {
    const current = get(params, path);
    if (path === FILM_DEVELOPMENT || path === PRINT_DEVELOPMENT) return minutes(current);
    return control ? controlValue(control, current, catalog) : plain(current);
  };

  // What has a control, then what hasn't: the lab scanner's in desktop's
  // order, the rest in the catalog's.
  const candidates = controls.map((c) => ({ ...c, hidden: false }));
  const shown = new Set(controls.map((c) => c.path));
  const hidden = (path, title) => candidates.push({ path, title: title ?? desktopTitle(path) ?? fallbackTitle(path, modules), hidden: true });
  const lab = labScanTitles();
  for (const [path, title] of lab) if (carried.includes(path) && !shown.has(path)) hidden(path, title);
  for (const path of carried) {
    if (shown.has(path) || lab.some(([p]) => p === path)) continue;
    // An array whose elements have controls: the others by element.
    const defaults = get(catalog.defaults, path);
    if (Array.isArray(defaults) && defaults.some((_, i) => shown.has(`${path}.${i}`))) {
      defaults.forEach((_, i) => { if (!shown.has(`${path}.${i}`)) hidden(`${path}.${i}`); });
    } else {
      hidden(path);
    }
  }

  const rows = [], taken = new Set();
  for (const { path, title, control, hidden: unseen } of candidates) {
    const joined = catalog.preset_joined.find((j) => under(path, j));
    const entry = joined ?? path;
    const group = groups.find((g) => g.paths.some((leaf) => under(entry, leaf) || under(leaf, entry)));
    // The film and paper rows are the choice's own.
    if (!group || group.id === "film" || taken.has(entry) || NEVER_OFFERED.includes(path)) continue;
    if (negative && catalog.preset_not_from_negative.some((p) => under(entry, p))) continue;
    if (withoutEffect(entry, params, stock)) continue;
    const paths = joined ? carried.filter((p) => under(p, joined)) : [path];
    if (!paths.some(changed)) continue;
    taken.add(entry);
    const row = { group: group.id, entry, paths, title: desktopTitle(entry) ?? title, value: "", hidden: unseen };
    if (entry === WHITE_BALANCE) {
      const mode = get(params, `${WHITE_BALANCE}.mode`);
      row.value = tr(optionTitle(mode));
      if (mode === "custom") {
        row.value += `, ${formatValue(get(params, `${WHITE_BALANCE}.temperature`), 1)} K, ${formatValue(get(params, `${WHITE_BALANCE}.tint`), 0.01)}`;
      }
    } else if (joined) {
      // A B&W film has one channel, but three grain sublayers like any other.
      const lanes = stock?.bw && !joined.endsWith("particle_scale_sublayers") ? 1 : 3;
      row.value = Array.from({ length: lanes }, (_, i) => {
        const lane = controls.find((c) => c.path === `${joined}.${i}`)?.control;
        const current = get(params, `${joined}.${i}`);
        return lane ? formatValue(current, lane.step) : plain(current);
      }).join(" / ");
    } else {
      row.value = value(path, control);
    }
    rows.push(row);
  }
  return rows;
}

// ---- What a preset holds ---------------------------------------------------

// What a preset saved from a choice says it holds, as desktop's tiles do
// (preset_sheet.rs Holds): "Grain only", "Lab without Grain, Prep, border".
// `includes` is its file's `negs_includes`; a group is named only if `takes`,
// the params paths applying it overwrites (the importer's), has some of it.
export function holdsSummary({ catalog, includes, takes }) {
  const { controls, modules } = webControls();
  const lab = labScanTitles();
  const amount = ` · ${tr("Amount")}`;
  // "Grain · Amount" is the module's main setting: "Grain".
  const named = (entry) => {
    const title = desktopTitle(entry) ?? controls.find((c) => c.path === entry)?.title ?? lab.find(([p]) => p === entry)?.[1]
      ?? fallbackTitle(entry, modules);
    return title.endsWith(amount) ? title.slice(0, -amount.length) : title;
  };
  const taken = (entry) => takes.some((p) => under(p, entry) || under(entry, p));
  const short = { lab: tr("Lab"), scan: tr("Scan"), white_balance: tr("white balance"), prep: tr("Prep"), vignette: tr("vignette") };
  const names = [];
  for (const id of GROUP_IDS) {
    if (id === "film") {
      if (includes.film && includes.paper) names.push(tr("film and paper"));
      else if (includes.film) names.push(tr("film"));
      else if (includes.paper) names.push(tr("paper"));
    } else if (id === "border") {
      if (includes.border) names.push(tr("border"));
    } else if (catalog.preset_groups.find((g) => g.id === id)?.paths.some(taken)) {
      const pick = includes[id];
      if (pick?.only) {
        const only = pick.only.filter(taken).map(named);
        if (only.length) names.push(only.join(tr(", ")));
      } else if (pick?.except) {
        names.push(pick.except.length
          ? tr("{group} without {names}", { group: short[id], names: pick.except.map(named).join(tr(", ")) })
          : short[id]);
      }
    }
  }
  const text = names.join(tr(", ")).replace(/^./, (c) => c.toUpperCase());
  return names.length === 1 ? tr("{names} only", { names: text }) : text;
}

// ---- The border ------------------------------------------------------------

// The files' name for the web's plain mat "solid" is "white".
export const borderFromFile = (border) => ({ ...border, style: border.style === "white" ? "solid" : border.style });

export function borderToFile(border) {
  const out = Object.fromEntries(Object.keys(DEFAULT_BORDER).map((key) => [key, border[key]]));
  if (out.style === "solid") out.style = "white";
  return out;
}

// "Solid, white, 3%".
export function borderSummary(border) {
  const style = STYLES.find((s) => s.id === border.style);
  const parts = [style ? tr(style.title) : border.style];
  const mat = border.style === "solid" || border.style === "keyline";
  if (mat) parts.push(border.color === "#ffffff" ? tr("white") : border.color === "#000000" ? tr("black") : border.color);
  const width = mat ? border.width : border.style === "film" ? border.filmWidth : 0;
  if (width > 0) parts.push(`${Number((width * 100).toFixed(2))}%`);
  return parts.join(tr(", "));
}

// ---- The choice ------------------------------------------------------------

// Before the first preset, everything but Prep and Border.
const onAtFirst = (id) => id !== "prep" && id !== "border";

// The choice for one copy of the edit and the border, as they are now:
// { film, paper, params, border, groups }, each group { id, title, rows, rest,
// dimmed, summary, remembered } and each row changedSettings' with `ticked`.
// `rest` is "Everything else, at its default" (the border's one tick);
// `dimmed` says why a group can't be saved. `remembered`: rememberedGroups'
// result from the last preset, or null.
export function presetChoice({ catalog, film, paper, params, border, remembered = null }) {
  const stock = stockOf(catalog, film, false);
  const copy = atStockNull(catalog, stock, stockOf(catalog, paper, true), params);
  const changed = rowsOf(catalog, stock, copy);
  const negative = copy.workflow?.route === NEGATIVE_ROUTE;
  const name = (id) => catalog.profiles.find((p) => p.id === id)?.name ?? id;
  const scanner = get(copy, "lab_scan.active") ? scannerName(get(copy, "lab_scan.scanner")) : null;
  const shownOn = scanner ?? (get(copy, "io.scan_film") ? null : name(paper));
  const groups = GROUP_IDS.map((id) => {
    const group = {
      id, title: groupTitle(id), rows: changed.filter((r) => r.group === id).map((r) => ({ ...r, ticked: false })),
      rest: false, dimmed: null, summary: "",
      remembered: Array.isArray(remembered) ? remembered.includes(id) : onAtFirst(id),
    };
    if (id === "film") {
      const row = (title, value, paths, hidden) => ({ group: id, entry: "", paths, title, value, hidden, ticked: false });
      group.rows = [
        row(tr("Film"), name(film), [], false),
        row(tr("Paper"), shownOn ?? tr("not printed"), ["io.scan_film", "lab_scan.active", "lab_scan.scanner"], scanner !== null),
      ];
      group.summary = shownOn === null
        ? tr("{film}, not printed", { film: name(film) })
        : tr("{film} on {paper}", { film: name(film), paper: shownOn });
    } else if (id === "prep" && negative) {
      group.rows = [];
      group.dimmed = tr("not on a negative");
    } else if (id === "prep" && !group.rows.length) {
      group.dimmed = tr("nothing set");
    } else if (id === "border") {
      if (border.enabled) group.summary = borderSummary(border);
      else group.dimmed = tr("no border");
    }
    setGroup(group, group.remembered);
    return group;
  });
  return { film, paper, params: copy, border: { ...border }, groups };
}

const groupOf = (choice, id) => choice.groups.find((g) => g.id === id);

function setGroup(group, on) {
  if (group.dimmed !== null) return;
  for (const row of group.rows) row.ticked = on;
  group.rest = on && group.id !== "film";
}

// A group's tick: "on", "off" or "mixed".
export function groupTick(group) {
  if (group.dimmed !== null) return "off";
  const ticks = group.rows.map((r) => r.ticked);
  if (group.id !== "film") ticks.push(group.rest);
  if (ticks.some((t) => t !== ticks[0])) return "mixed";
  return ticks[0] ? "on" : "off";
}

// The line at the right of a group's row.
export function groupValue(group) {
  if (group.dimmed !== null) return group.dimmed;
  if (group.id === "film" || group.id === "border") return group.summary;
  const n = group.rows.length, ticked = group.rows.filter((r) => r.ticked).length;
  if (!n) return tr("at default");
  return ticked > 0 && ticked < n ? tr("{ticked} of {n} changed", { ticked, n }) : tr("{n} changed", { n });
}

export const canOpen = (group) => group.id !== "border" && group.rows.length > 0;

// A group's tick clicked: all on from a dash or off, else off.
export function toggleGroup(choice, id) {
  const group = groupOf(choice, id);
  setGroup(group, groupTick(group) !== "on");
}

export function toggleRow(choice, id, index) {
  const row = groupOf(choice, id).rows[index];
  if (row) row.ticked = !row.ticked;
}

export function toggleRest(choice, id) {
  const group = groupOf(choice, id);
  if (hasRest(id) && group.dimmed === null) group.rest = !group.rest;
}

export function setAll(choice, on) {
  for (const group of choice.groups) setGroup(group, on);
}

// Whether anything is ticked.
export const canSave = (choice) => choice.groups.some((g) => groupTick(g) !== "off");

// The groups to start ticked next time (a partly ticked one counts as on; a
// dimmed one keeps what it had). Single ticks aren't remembered.
export function rememberedGroups(choice) {
  return choice.groups.filter((g) => (g.dimmed !== null ? g.remembered : groupTick(g) !== "off")).map((g) => g.id);
}

// The choice as the exporter takes it (spektrafilm_core::preset_selection).
export function selectionOf(choice) {
  const out = {};
  for (const group of choice.groups) {
    if (group.id === "film") {
      [out.film, out.paper] = group.rows.map((r) => r.ticked);
    } else if (group.id !== "border" && groupTick(group) !== "off") {
      const entries = (ticked) => group.rows.filter((r) => r.ticked === ticked).map((r) => r.entry);
      out[group.id] = group.rest ? { except: entries(false) } : { only: entries(true) };
    }
  }
  return out;
}

// engine.js exportPreset's arguments: film, paper, params, selection and, with
// Border ticked, the border.
export function exportArguments(choice) {
  const border = groupTick(groupOf(choice, "border")) === "on" ? JSON.stringify(borderToFile(choice.border)) : undefined;
  return [choice.film, choice.paper, JSON.stringify(choice.params), JSON.stringify(selectionOf(choice)), border];
}
