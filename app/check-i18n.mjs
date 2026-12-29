// node app/check-i18n.mjs
// Checks the desktop GPUI app's Czech dictionary (crates/negs-app/locales/cs.jsonc),
// mirroring android/check-i18n.mjs:
// - Extracts every string passed through i18n (tr, tr_static, tr_str, trf,
//   tr_plural, tr_plural_args) across crates/negs-app/src and app/src, plus
//   static UI tables (help.rs, schema.rs, state.rs, settings_window.rs,
//   border.rs, theme.rs, crop.rs, sheet.rs, edits.rs, batch.rs, dodge_burn.rs,
//   compare.rs).
// - Verifies zero duplicates, zero missing keys (outside KEPT), zero unused
//   keys, matching {placeholder} sets (stripping [few] plural suffix), and
//   ASCII-only `&` mnemonics in Czech menu strings.
import { readFileSync, readdirSync, statSync } from "node:fs";

const here = new URL(".", import.meta.url);
const read = (path) => readFileSync(new URL(path, here), "utf8");

function walkRs(dir, out = []) {
  const full = new URL(dir, here);
  for (const name of readdirSync(full)) {
    const child = `${dir}/${name}`;
    const st = statSync(new URL(child, here));
    if (st.isDirectory()) {
      walkRs(child, out);
    } else if (name.endsWith(".rs") && !name.includes("test") && !name.includes("fixture") && !name.includes("bench")) {
      out.push(child);
    }
  }
  return out;
}

function stripTests(text) {
  const idx = text.indexOf("#[cfg(test)]");
  return idx >= 0 ? text.slice(0, idx) : text;
}

// Same parser contract as crates/negs-app/src/i18n.rs::parse_jsonc_pairs().
function parse(text) {
  const strings = [];
  for (let i = 0; i < text.length;) {
    if (text.startsWith("//", i)) {
      const end = text.indexOf("\n", i);
      i = end < 0 ? text.length : end;
      continue;
    }
    if (text[i] === '"') {
      let j = i + 1;
      while (j < text.length && text[j] !== '"') j += text[j] === "\\" ? 2 : 1;
      strings.push(JSON.parse(text.slice(i, j + 1)));
      i = j + 1;
      continue;
    }
    i++;
  }
  if (strings.length % 2) throw new Error(`an odd number of strings: ${strings.length}`);
  const pairs = [];
  for (let k = 0; k < strings.length; k += 2) pairs.push([strings[k], strings[k + 1]]);
  return pairs;
}

const LITERAL = /"(?:[^"\\\n]|\\.)*"/g;
const unquote = (lit) => JSON.parse(lit.replace(/\\u\{([0-9a-fA-F]+)\}/g, (_, h) => {
  const cp = parseInt(h, 16);
  return cp <= 0xffff ? `\\u${cp.toString(16).padStart(4, "0")}` : String.fromCodePoint(cp);
}));

function addFromMatch(set, lit) {
  try {
    const val = unquote(lit);
    if (val) set.add(val);
  } catch {
    // ignore malformed regex matches
  }
}

function extractEnglish() {
  const strings = new Set();
  const rsFiles = [...walkRs("../crates/negs-app/src"), ...walkRs("src")];
  for (const rel of rsFiles) {
    const src = stripTests(read(rel));
    // Direct i18n calls.
    for (const m of src.matchAll(/\b(?:tr_static|tr|tr_str|trf|tr_ref)\(\s*("(?:[^"\\\n]|\\.)*")/g)) {
      addFromMatch(strings, m[1]);
    }
    // tr_static(if cond { "a" } else { "b" })
    for (const m of src.matchAll(/\b(?:tr_static|tr|tr_str)\(\s*if\b[^;{]*?("(?:[^"\\\n]|\\.)*")[^;{]*?\belse\b[^;{]*?("(?:[^"\\\n]|\\.)*")/g)) {
      addFromMatch(strings, m[1]);
      addFromMatch(strings, m[2]);
    }
    // tr_plural / tr_plural_args: extract all three string args.
    for (const m of src.matchAll(/\btr_plural(?:_args)?\([\s\S]*?,[\s\r\n]*("(?:[^"\\\n]|\\.)*"),[\s\r\n]*("(?:[^"\\\n]|\\.)*"),[\s\r\n]*("(?:[^"\\\n]|\\.)*")/g)) {
      addFromMatch(strings, m[1]);
      addFromMatch(strings, m[2]);
      addFromMatch(strings, m[3]);
    }
    // match arms directly inside tr_static(match ... { ... })
    for (const m of src.matchAll(/\btr_static\(\s*match\b[\s\S]*?\}\s*\)/g)) {
      for (const l of m[0].matchAll(/=>\s*("(?:[^"\\\n]|\\.)*")/g)) addFromMatch(strings, l[1]);
    }
  }

  // Static tables whose values are translated dynamically at lookup time.
  const help = stripTests(read("../crates/negs-app/src/help.rs"));
  for (const m of help.matchAll(/pub const \w+: &str = ("(?:[^"\\\n]|\\.)*");/g)) addFromMatch(strings, m[1]);
  for (const m of help.matchAll(/\("[^"]+",\s*("(?:[^"\\\n]|\\.)*")\)/g)) addFromMatch(strings, m[1]);

  const schema = stripTests(read("../crates/negs-app/src/inspector_view/schema.rs"));
  for (const m of schema.matchAll(/\bKind::(?:Section|Footer|Toggle|BorderToggle|Choice|BorderSlider|BalancePrint|LabStepper)\(\s*("(?:[^"\\\n]|\\.)*")/g)) addFromMatch(strings, m[1]);
  for (const m of schema.matchAll(/\bKind::Group\s*\{\s*title:\s*("(?:[^"\\\n]|\\.)*")/g)) addFromMatch(strings, m[1]);
  for (const m of schema.matchAll(/pub const SIZE_MODES: \[&str; 2\] = \[([^\]]+)\];/g)) {
    for (const l of m[1].matchAll(LITERAL)) addFromMatch(strings, l[0]);
  }
  for (const m of schema.matchAll(/pub const MORE_HELP: &str = ("(?:[^"\\\n]|\\.)*");/g)) addFromMatch(strings, m[1]);
  for (const m of schema.matchAll(/pub const (?:FIND|CROP|ROLL|ROLL_FILTRATION|BALANCE|FLAT_FIELD)_BUTTONS:[\s\S]*?\];/g)) {
    for (const p of m[0].matchAll(/\(\s*("(?:[^"\\\n]|\\.)*"),\s*("(?:[^"\\\n]|\\.)*")\s*\)/g)) {
      addFromMatch(strings, p[1]);
      addFromMatch(strings, p[2]);
    }
  }
  for (const m of schema.matchAll(/Kind::BalancePrint\("[^"]*",\s*("(?:[^"\\\n]|\\.)*")\)/g)) addFromMatch(strings, m[1]);
  for (const m of schema.matchAll(/Kind::FilterLink\(("(?:[^"\\\n]|\\.)*")\)/g)) addFromMatch(strings, m[1]);

  const state = stripTests(read("../crates/negs-app/src/state.rs"));
  for (const m of state.matchAll(/\btitle:\s*("(?:[^"\\\n]|\\.)*")/g)) addFromMatch(strings, m[1]);
  for (const m of state.matchAll(/\bAdjustment::(?:Slider|Toggle|Choice)\s*\{\s*title:\s*("(?:[^"\\\n]|\\.)*")/g)) addFromMatch(strings, m[1]);
  for (const m of state.matchAll(/pub const NEGS_BUILT_HINT: &str = ("(?:[^"\\\n]|\\.)*");/g)) addFromMatch(strings, m[1]);
  const bwBlock = state.match(/pub fn bw_title[\s\S]*?\n\}/);
  if (bwBlock) for (const l of bwBlock[0].matchAll(/Some\(("(?:[^"\\\n]|\\.)*")\)/g)) addFromMatch(strings, l[1]);
  const optBlock = state.match(/pub fn option_title[\s\S]*?\n\}/);
  if (optBlock) for (const l of optBlock[0].matchAll(/=>\s*("(?:[^"\\\n]|\\.)*")/g)) addFromMatch(strings, l[1]);
  const ffBlock = state.match(/pub const FILM_FORMATS[\s\S]*?\];/);
  if (ffBlock) for (const p of ffBlock[0].matchAll(/\(\s*("(?:[^"\\\n]|\\.)*")/g)) addFromMatch(strings, p[1]);
  const cfBlock = state.match(/pub fn effect[\s\S]*?\n\}/);
  if (cfBlock) for (const l of cfBlock[0].matchAll(/=>\s*("(?:[^"\\\n]|\\.)*")/g)) addFromMatch(strings, l[1]);
  const filtBlock = state.match(/pub const FILTER_LINK_HELP|impl FilterLink[\s\S]*?pub fn links/);
  if (filtBlock) for (const l of filtBlock[0].matchAll(/=>\s*("(?:[^"\\\n]|\\.)*")/g)) addFromMatch(strings, l[1]);

  const settings = stripTests(read("src/settings_window.rs"));
  for (const m of settings.matchAll(/^const (?:NEW_PHOTOS|SEPARATE_JPEGS|PAIRED_JPEGS|PAIRED_JPEGS_WINDOWS|SIDECARS_ON|SIDECARS_OFF|LIGHTROOM_CLOUD|LIGHTROOM_CLASSIC): &str = ("(?:[^"\\\n]|\\.)*");/gm)) {
    addFromMatch(strings, m[1]);
  }
  for (const m of settings.matchAll(/\bRow::(?:Section|Tick|List)\(\s*("(?:[^"\\\n]|\\.)*")/g)) addFromMatch(strings, m[1]);
  for (const m of settings.matchAll(/\bHint::Text\(\s*("(?:[^"\\\n]|\\.)*")/g)) addFromMatch(strings, m[1]);
  const tabBlock = settings.match(/impl Tab \{[\s\S]*?\n\}/);
  if (tabBlock) for (const l of tabBlock[0].matchAll(/=>\s*("(?:[^"\\\n]|\\.)*")/g)) addFromMatch(strings, l[1]);

  const edits = stripTests(read("../crates/negs-app/src/edits.rs"));
  const editsTabBlock = edits.match(/pub fn title\(self\)[\s\S]*?\n    \}/);
  if (editsTabBlock) for (const l of editsTabBlock[0].matchAll(/=>\s*("(?:[^"\\\n]|\\.)*")/g)) addFromMatch(strings, l[1]);
  const labScanBlock = edits.match(/pub const LAB_SCAN_EDITS[\s\S]*?\];/);
  if (labScanBlock) for (const p of labScanBlock[0].matchAll(/\(\s*("(?:[^"\\\n]|\\.)*")/g)) addFromMatch(strings, p[1]);
  for (const s of ["Lens blur", "Scan film directly", "Output", "On", "Off", "Changed", "Match camera brightness", "Exposure", "White balance", "Temperature (K)", "Tint", "Cast removal", "Auto exposure", "Metering", "Lens corrections", "Film format", "Lens blur (µm)", "Color filter", "Film development", "Print development", "Colour space", "Encode with the colour space’s curve", "Image size", "Border", "None", "edit", "edits", "edits[few]", "{n} more: {names}…", "Hide {names}"]) {
    strings.add(s);
  }

  // Extra strings passed indirectly.
  for (const s of ["Green", "Yellow-green", "Yellow", "Orange", "Red", "Negative", "Slide", "Cinema", "B&W", "Scanners", "Cine Print", "Favourites", "Scan", "Lab Scanners", "Frontier", "Noritsu", "Neutral", "Raw negative", "Color Negative", "Color Slide", "Motion Picture", "Infrared", "Black & White", "Papers", "Motion Picture Print", "Keep paper when changing film", "camera", "ISO", "shutter", "aperture", "focal length", "film", "paper", "Your negative", "Read the photograph as a scan of a colour negative", "Cast removal", "the camera", "the original", "off", "on", "White", "Black", "Warm", "Cream", "Lightroom", "Lightroom Classic", "Reset to {value}", "PNG {bits}-bit", "TIFF {bits}-bit", "HEIC {bits}-bit lossless", "HEIC {bits}-bit {quality}", "35mm needs a 3:2 or 3:4 photograph. This one is {ratio}; crop it to 3:2 or 4:3 to use it.", "Crossover measured ({pct}% confidence).", " Takes {number} stop on {film}.", " Takes {number} stops on {film}.", " Takes {number} stop on {film}; auto exposure gives it.", " Takes {number} stops on {film}; auto exposure gives it.", "The preview shows {pct} of these pixels. Exports develop all of them; inspect grain in an exported file.", "from {name}", "{name} is gone, so Automatic: {fallback}", "{items} and {last}", "Compare {a} and {b}", "Compare with {a}", "Compare with {original}", "Compare {a} and {b} (C)", "Use at most {max} characters.", "“{name}” is reserved on Windows.", "Starts at {value} EV to match {reference}, held back to protect highlights.", "Starts at {value} EV to match {reference}.", "F&ilter", "Reset", "Import presets ({shortcut})", "Exporting {name}", "Delete the preset “{name}”?", "Open in {kind}", "Open {n} Photographs in {kind}", "Open {n} Photographs in {kind}[few]", "&Undo {action}", "&Redo {action}", "return keeps · esc goes back to {name}", "No papers match “{query}”", "No films match “{query}”", "Keep this paper (Return)", "Keep this film (Return)", "from macOS", "from Windows", "from XRandR", "from the X root window", "from colord", "from the compositor", "sRGB: the canvas isn’t converted", "sRGB: no display profile found", "sRGB: on Wayland the monitor’s profile is the desktop’s to apply", "sRGB: under XWayland the monitor’s profile is the desktop’s to apply", "The desktop may apply its own profile too; turn that off, or the photograph is corrected twice.", "The compositor converts the window for this display too, so the photograph is corrected twice; Automatic leaves it to the compositor.", "A frame of the bare light, shot with the roll's camera, lens and aperture.", "On another paper than its roll, so it has its own filtration.", "This frame has its own filtration.", "1 photograph skipped: it doesn't look like a negative.", "{n} photographs skipped: they don't look like negatives.", "{n} photographs skipped: they don't look like negatives.[few]", "A repair was made with lens corrections {made} and may no longer cover its dust. Check it in Retouch.", "{n} repairs were made with lens corrections {made} and may no longer cover their dust. Check them in Retouch.", "{n} repairs were made with lens corrections {made} and may no longer cover their dust. Check them in Retouch.[few]", "1 match · return tries the first", "{n} matches · return tries the first", "{n} matches · return tries the first[few]", "{n} more control…", "{n} more controls…", "{n} more controls[few]", "Hide {n} control", "Hide {n} controls", "Hide {n} controls[few]", "Export Photograph…", "Export {n} Photographs…", "Export {n} Photographs…[few]", "Move to Trash…", "Move {n} Photographs to Trash…", "Move {n} Photographs to Trash…[few]", "Move to Recycle Bin…", "Move {n} Photographs to Recycle Bin…", "Move {n} Photographs to Recycle Bin…[few]", "1 repair on this photograph", "{n} repairs on this photograph", "{n} repairs on this photograph[few]", "Export Photograph", "Export {n} Photographs", "Export {n} Photographs[few]", "Change Adjustment", "Change Border", "Change Film", "Change Paper"]) {
    strings.add(s);
  }
  strings.delete(" ");
  return strings;
}

const KEPT = new Set([
  "Negs", "OKLCh", "OKLrab", "CAM16-UCS", "ACES RGC", "sRGB", "Adobe RGB", "Display P3",
  "ProPhoto RGB", "Adobe RGB (1998)", "Black Pro-Mist", "Glimmerglass", "Pro-Mist", "CineBloom",
  "Hanatos 2025", "Arctic 2026 (Beta 04)", "Mallett 2019", "Athanor 2027", "Frontier", "Noritsu",
  "Lightroom", "Lightroom Classic", "HyperTone", "ISO", "35mm", "16:9", "3:2", "4:3", "5:4", "7:5",
  "Name_Film", "★", "★★", "★★★", "★★★★", "★★★★★", "RGB", "IR Chrome", "550 nm (OG550)",
  "Kodak Aerochrome 1443", "Full-Spectrum RAW", "D55", "D50", "D65",
  "35mm (24×36)", "645 (41.5×56)", "6×6 (56×56)", "6×7 (56×69)", "6×9 (56×84)", "4×5 in", "8×10 in",
]);

const holes = (s) => [...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort().join(",");
const stripVariant = (s) => s.replace(/\[[^\]]+\]$/, "");

const badMnemonic = (s) => {
  for (let i = 0; i < s.length - 1; i++) {
    if (s[i] === "&") {
      if (s[i + 1] === "&") { i++; continue; }
      const ch = s[i + 1];
      if (!/[A-Za-z0-9]/.test(ch)) return ch;
    }
  }
  return null;
};

const english = extractEnglish();
const dictPath = "../crates/negs-app/locales/cs.jsonc";
const pairs = parse(read(dictPath));
const own = new Map();
let failed = false;
const fail = (msg) => { failed = true; console.error(msg); };

for (const [en, cs] of pairs) {
  if (own.has(en)) fail(`duplicate key: ${JSON.stringify(en)}`);
  own.set(en, cs);
}
for (const [en, cs] of own) {
  if (!english.has(en)) fail(`unused entry: ${JSON.stringify(en)}`);
  if (holes(stripVariant(en)) !== holes(cs)) fail(`placeholders differ: ${JSON.stringify(en)} -> ${JSON.stringify(cs)}`);
  const bad = badMnemonic(cs);
  if (bad !== null) fail(`non-ASCII mnemonic &${bad} in ${JSON.stringify(en)} -> ${JSON.stringify(cs)}`);
}
const missing = [...english].filter((s) => !own.has(s) && !KEPT.has(s));
for (const s of missing) fail(`missing: ${JSON.stringify(s)}`);

console.log(`cs (desktop): ${english.size} strings, ${english.size - missing.length} translated, ${missing.length} missing, ${own.size} entries`);
process.exit(failed ? 1 : 0);
