// Writes film-borders/films.json, the films with a 35mm edge print and their
// names: the engine's edge-print table (film35.rs STOCKS) joined with each
// profile's name. Films printed alike (Portra 800 and its push profiles)
// appear once. build.sh runs it.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import init, { stocks } from "./pkg/negs_borders_wasm.js";

const here = dirname(fileURLToPath(import.meta.url));
const profiles = join(here, "..", "data", "profiles");
await init({ module_or_path: readFileSync(join(here, "pkg/negs_borders_wasm_bg.wasm")) });

const seen = new Map();
for (const s of JSON.parse(stocks())) {
  const path = join(profiles, `${s.id}.json`);
  if (!existsSync(path)) continue;
  const name = JSON.parse(readFileSync(path, "utf8")).info?.name ?? s.id;
  const key = `${s.kind}|${s.print}|${s.words.join(" ")}`;
  const film = { id: s.id, name, kind: s.kind, words: s.words };
  if (!seen.has(key) || name.length < seen.get(key).name.length) seen.set(key, film);
}
const films = [...seen.values()].sort((a, b) => a.name.localeCompare(b.name, "en", { numeric: true }));
films.push({ id: "generic", name: "No name, numbers only", kind: "neg", words: [] });
writeFileSync(join(here, "films.json"), JSON.stringify(films) + "\n");
console.error(`film-borders/films.json: ${films.length} films`);
