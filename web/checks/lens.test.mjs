// node --test web/checks/lens.test.mjs   (after bash web/build.sh)
// Lens corrections in the browser engine: the sample, a Nikon Z linear DNG
// that is developed already, is left alone; the bare database loads; and the
// routes that decode a photograph agree on what can correct it. The maths and
// the matching are cargo test -p spektrafilm-io lens.
// SPEKTRAFILM_LENS_RAW=<a camera RAW without its own corrections, such as a
// NEF> also corrects a real one, by the piece as an export does.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const web = join(dirname(fileURLToPath(import.meta.url)), "..");
const wasm = await import("../pkg/spektrafilm_wasm.js");
await wasm.default({ module_or_path: readFileSync(join(web, "pkg/spektrafilm_wasm_bg.wasm")) });
const CAP = 0.25e6;

function decode(bytes, lens, route = wasm.decodeAuto) {
  const d = route(bytes, 0, CAP, "{}", lens);
  const out = { pixels: d.takePixels(), width: d.width, height: d.height, lens: d.lens };
  d.free();
  return out;
}
const same = (a, b) => a.length === b.length && a.every((v, i) => Object.is(v, b[i]));

test("a developed DNG has nothing to correct", () => {
  assert.throws(() => wasm.useLensDatabase(new TextEncoder().encode("{}")));
  wasm.useLensDatabase(readFileSync(join(web, "../data/lensfun/lensfun.json")));
  const sample = readFileSync(join(web, "sample/DSC_6028.dng"));
  const [off, on] = [decode(sample, false), decode(sample, true)];
  assert.equal(on.lens, off.lens);
  if (on.lens === undefined) assert.ok(same(off.pixels, on.pixels));
});

const raw = process.env.SPEKTRAFILM_LENS_RAW;
test("a camera RAW is corrected for the lens the database names", { skip: !raw }, () => {
  const bytes = readFileSync(raw);
  const [off, on] = [decode(bytes, false), decode(bytes, true)];
  assert.ok(on.lens, "a lens by name");
  assert.equal(off.lens, on.lens, "the switch shows either way");
  assert.deepEqual([on.width, on.height], [off.width, off.height]);
  assert.ok(!same(off.pixels, on.pixels));
  console.log(`${on.lens}: ${on.width}×${on.height}`);
});
