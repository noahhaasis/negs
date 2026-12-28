// A lab scan's full-resolution export agrees with the settled preview, with the
// scanner's frame-wide corrections (auto balance, HyperTone) at their
// strongest. At phone size the export is tiled, which is what this guards:
// tiles that meter themselves come out as blocks.
//   node web/serve.mjs &
//   VIEW=390x844@3m node web/cdp.mjs 'http://localhost:8137/?lang=en' web/checks/lab-scan-export.js 6000
// `failures` is empty when all is well.
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const out = { failures: [] };
const settle = async () => {
  await wait(150);
  for (let i = 0; i < 2400 && !(negs.idle() && !negs.match().pending && !negs.match().solving && negs.renders.at(-1)?.interactive === false); i++) await wait(25);
  await wait(100);
};
for (let i = 0; i < 400 && !globalThis.negs?.renders; i++) await wait(50);
await negs.open("/sample/DSC_6377.dng");
await negs.whenDeveloped();
await settle();
const full = document.getElementById("full-export");
if (!full.checked) {
  full.checked = true;
  full.dispatchEvent(new Event("change"));
  await settle();
}

// The export's JPEG, taken from the download link.
let blob = null;
const click = HTMLAnchorElement.prototype.click;
HTMLAnchorElement.prototype.click = function () { blob = fetch(this.href).then((r) => r.blob()); };
// Grain and glare differ between sizes by design.
negs.edit("film_render.grain.active", false);
negs.edit("print_render.glare.active", false);
const paper = document.getElementById("paper");
paper.value = "negs.scanner.frontier";
paper.dispatchEvent(new Event("change"));
await settle();
negs.edit("lab_scan.auto", "color");
negs.edit("lab_scan.hypertone", 1);
await settle();
document.getElementById("export").click();
for (let i = 0; i < 4800 && !blob; i++) await wait(50);
HTMLAnchorElement.prototype.click = click;
const image = await createImageBitmap(await blob);

// Both at 960 px, compared in blocks of 40, so that fine detail the two
// downscales differ by averages out and a tile's own correction doesn't.
const preview = await negs.read(960);
const canvas = new OffscreenCanvas(preview.width, preview.height).getContext("2d");
canvas.imageSmoothingQuality = "high";
canvas.drawImage(image, 0, 0, preview.width, preview.height);
const a = canvas.getImageData(0, 0, preview.width, preview.height).data, b = new Uint8Array(preview.rgba);
let worst = 0;
for (let y = 0; y + 40 <= preview.height; y += 40) {
  for (let x = 0; x + 40 <= preview.width; x += 40) {
    for (let c = 0; c < 3; c++) {
      let sum = 0;
      for (let j = y; j < y + 40; j++) for (let i = x; i < x + 40; i++) sum += a[(j * preview.width + i) * 4 + c] - b[(j * preview.width + i) * 4 + c];
      worst = Math.max(worst, Math.abs(sum) / 1600);
    }
  }
}
out.export = `${image.width}x${image.height}`;
out.worstBlock = Math.round(worst * 100) / 100;
if (!(worst < 6)) out.failures.push(`the export differs from the preview by ${out.worstBlock} levels in a block`);
return out;
