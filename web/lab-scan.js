// The lab scanner's rules: what the paper list offers besides the papers, what
// choosing one of them changes, and what the Lab Scanner controls show while a
// value is unset. Desktop's (crates/negs-app/src/state.rs `choosing`,
// `choosing_lab_scanner`, `choosing_raw_negative`; tray_rules.rs
// `with_scanners`), with no page, so Node can test them. `params` is the edit's
// RuntimeParams as JSON; `film` its catalog entry.
import { scannerName } from "./preset-edits.js";
import { tr } from "./i18n.mjs";

export const SCANNERS = ["frontier", "noritsu", "neutral"];
// The list's entries that aren't papers, under desktop's ids.
const ENTRY = "negs.scanner.";
export const scannerEntry = (id) => ENTRY + id;
export const RAW_NEGATIVE = `${ENTRY}raw`;
export const isScanEntry = (id) => id.startsWith(ENTRY);

export const labScanning = (params) => !!params.lab_scan?.active;
export const scannerId = (params) => (SCANNERS.includes(params.lab_scan?.scanner) ? params.lab_scan.scanner : "frontier");
// A scanner whose Auto balance sets the brightness. Match camera brightness
// rests then: solved on top of it, matches came out at −1.8 to −2.9 EV.
export const autoBalanced = (params) => labScanning(params) && (params.lab_scan.auto ?? "off") !== "off";
// Any of the scanner's own settings changed (desktop's `lab_tuning_modified`).
export const tuned = (params) => Object.values(params.lab_scan?.tuning ?? {}).some((v) => v !== null && v !== undefined);
// "Frontier", or "Frontier, tuned": the paper menu's and the heading's name.
export const scannerLabel = (params) => {
  const scanner = scannerName(scannerId(params));
  return tuned(params) ? tr("{scanner}, tuned", { scanner }) : scanner;
};

// The list's first group. A slide is a positive already: no raw negative.
export const entries = (film) => [
  ...SCANNERS.map((id) => ({ id: scannerEntry(id), name: scannerName(id) })),
  ...(film?.positive ? [] : [{ id: RAW_NEGATIVE, name: tr("Raw negative") }]),
];

// The list's selected entry: the scanner, Raw negative, the paper, or null for
// a slide scanned directly, which is none of them.
export function selectedEntry({ paper, params }, film) {
  if (labScanning(params)) return scannerEntry(scannerId(params));
  if (params.io?.scan_film) return film?.positive ? null : RAW_NEGATIVE;
  return paper;
}

// Chooses a scanner or Raw negative, in place. The paper is remembered.
export function chooseEntry(id, params) {
  params.lab_scan ??= {};
  if (id === RAW_NEGATIVE) {
    params.lab_scan.active = false;
    (params.io ??= {}).scan_film = true;
  } else {
    params.lab_scan.active = true;
    params.lab_scan.scanner = id.slice(ENTRY.length);
  }
}

// What choosing a paper changes besides the paper: it takes over from a lab
// scanner and from a direct scan, in place.
export function printOnPaper(params) {
  (params.lab_scan ??= {}).active = false;
  (params.io ??= {}).scan_film = false;
}

// The scanner's own value for `film`, from the catalog, which a setting shows
// while unset: `hypertone`, or a `lab_scan.tuning` name.
export const lookDefault = (film, params, name) => film?.lab_scan?.[scannerId(params)]?.[name] ?? null;

// Vibrance damping and the protections act only on a saturation above 1.
export const saturationBoosted = (film, params) =>
  (params.lab_scan?.tuning?.saturation ?? lookDefault(film, params, "saturation") ?? 1) > 1 + 1e-6;

// The LUT's suggested name: film and paper, the scanner under a lab scan, or
// "direct_scan" when the film is scanned as it is.
export const lutName = (film, paper, params) =>
  `${film}_${labScanning(params) ? scannerId(params) : params.io?.scan_film ? "direct_scan" : paper}.cube`;
