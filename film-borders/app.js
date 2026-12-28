// Film Borders: the page. Photos stay File objects on this device; the
// border engine (worker.js) draws previews from small copies and the saved
// JPEGs from the files themselves. Every photo gets the same settings; only
// the 35mm frame number can count up from photo to photo, and each photo
// can be cropped, straightened and turned on its own.
import { zip } from "./zip.js";
import * as Crop from "./crop.js";

const $ = (id) => document.getElementById(id);
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

const KINDS = { neg: "Colour negative", slide: "Slide", bw: "Black and white" };
// id, name, the dial's engraving.
const STYLES = [["solid", "Solid", "MAT"], ["keyline", "Keyline", "LINE"], ["film", "120 film", "120"], ["35mm", "35mm film", "35"]];
const ANGLES = { solid: -78, keyline: -26, film: 26, "35mm": 78 };
const MATS = [["#ffffff", "White"], ["#f3efe6", "Paper"], ["#000000", "Black"], ["#7d7b76", "Grey"]];
const EDGES = [1080, 2048, 4096, 6000];
const DEFAULTS = {
  style: "35mm", width: 0.03, filmWidth: 0, line: 0.004, color: "#ffffff", lineColor: "#000000",
  film: "kodak_portra_400", custom: false, customText: "", customKind: "neg",
  frame: 1, countUp: true, longEdge: 4096, quality: 92, instagram: false,
};
const STORE = "negs-film-borders";

let s = { ...DEFAULTS };
try { Object.assign(s, JSON.parse(localStorage.getItem(STORE) ?? "{}")); } catch {}
const remember = () => { try { localStorage.setItem(STORE, JSON.stringify(s)); } catch {} };

let films = [{ id: "generic", name: "No name, numbers only", kind: "neg" }];
let roll = []; // { id, file, name, w, h (upright), crop, turns, still (small copy), thumb }
let sel = 0;
let menu = null;
let saving = false;
let cropping = null; // { f, session } while the selected photo is being cropped
let nextId = 1;

// The border engine.
function engine() {
  const worker = new Worker(new URL("worker.js", import.meta.url), { type: "module" });
  const pending = new Map();
  let n = 0;
  worker.onmessage = ({ data }) => {
    const p = pending.get(data.id);
    pending.delete(data.id);
    if (data.error) p.reject(new Error(data.error)); else p.resolve(data.result);
  };
  worker.onerror = (e) => {
    for (const p of pending.values()) p.reject(new Error(e.message || "The border engine stopped."));
    pending.clear();
  };
  const call = (op, args = {}, transfer = []) => new Promise((resolve, reject) => {
    const id = ++n;
    pending.set(id, { resolve, reject });
    worker.postMessage({ id, op, args }, transfer);
  });
  call.close = () => worker.terminate();
  return call;
}
const previews = engine();

// Deterministic 32-bit FNV-1a seed from a photograph's UTF-8 filename
// (matches `spektrafilm_io::film120::seed_from_str`).
const _utf8 = new TextEncoder();
const filmSeed = (name) => {
  let h = 0x811c9dc5;
  for (const b of _utf8.encode(name || "")) h = Math.imul(h ^ b, 0x01000193) >>> 0;
  return h;
};

// What the engine needs for photograph `f`: the same settings, plus `f`'s
// deterministic 120 film border seed.
const settingsJson = (f) => JSON.stringify({
  style: s.style, width: s.width, filmWidth: s.filmWidth, line: s.line, color: s.color, lineColor: s.lineColor,
  film: s.film, custom: s.custom ? { text: s.customText, kind: s.customKind } : null,
  instagram: s.instagram, seed: f ? filmSeed(f.name) : 0, longEdge: s.longEdge, quality: s.quality,
});

const ratio = (w, h) => Math.max(w, h) / Math.min(w, h);
const format = (w, h) => (Math.abs(ratio(w, h) / 1.5 - 1) <= 0.01 ? "full" : Math.abs(ratio(w, h) / (4 / 3) - 1) <= 0.01 ? "half" : null);
// A photo's size once cropped, straightened and turned.
const sizeOf = (f) => { const g = Crop.presentation(f.crop, f.turns, f.w, f.h); return [g.width, g.height]; };
const edited = (f) => f.turns !== 0 || f.crop.angle !== 0 || f.crop.x !== 0 || f.crop.y !== 0 || f.crop.width !== 1 || f.crop.height !== 1;
const editJson = (f) => JSON.stringify({ crop: { x: f.crop.x, y: f.crop.y, width: f.crop.width, height: f.crop.height, angle: f.crop.angle }, turns: f.turns });
const fits = (f) => s.style !== "35mm" || !!format(...sizeOf(f));
const named = (w, h) => {
  const found = [[1, "1:1"], [1.25, "5:4"], [1.5, "3:2"], [4 / 3, "4:3"], [16 / 9, "16:9"]].find(([v]) => Math.abs(ratio(w, h) / v - 1) <= 0.01);
  return found ? (w < h ? found[1].split(":").reverse().join(":") : found[1]) : `${ratio(w, h).toFixed(2)}:1`;
};
const accepted = () => roll.filter(fits);
const batch = () => accepted().length > 1;
const frameOf = (f) => (s.countUp && batch() ? s.frame + accepted().indexOf(f) : s.frame);
const film = () => films.find((f) => f.id === s.film) ?? films[0];
const pct = (v) => `${(v * 100).toFixed(1).replace(/\.0$/, "")}%`;
const edgeText = () => (s.custom ? s.customText.trim().toUpperCase() : film().words?.join("  ") ?? "");

// Top plate
function knurl(r0, r1, n, stroke) {
  let d = "";
  for (let i = 0; i < n; i++) {
    const a = (i / n) * Math.PI * 2;
    d += `M${(Math.sin(a) * r0).toFixed(2)} ${(-Math.cos(a) * r0).toFixed(2)}L${(Math.sin(a) * r1).toFixed(2)} ${(-Math.cos(a) * r1).toFixed(2)}`;
  }
  return `<path d="${d}" stroke="${stroke}" stroke-width="1.6"/>`;
}
const CAP = `<radialGradient id="capg" cx="38%" cy="30%" r="85%"><stop offset="0" stop-color="#fbfbf9"/><stop offset=".55" stop-color="#cdcec9"/><stop offset="1" stop-color="#8a8b87"/></radialGradient>`;
$("rewind").innerHTML = `<defs>${CAP}</defs><g transform="translate(29 29)"><circle r="27" fill="#3a3a3a"/>${knurl(27, 21, 48, "#0e0e0e")}<circle r="20" fill="url(#capg)" stroke="#7d7e7a"/><path d="M-7 0H7M0 -7V7" stroke="#141414" stroke-width="2"/></g>`;

function drawDial() {
  const labels = STYLES.map(([id, title, short]) => `<g class="${s.style === id ? "on" : ""}" role="radio" tabindex="${s.style === id ? 0 : -1}" aria-checked="${s.style === id}" aria-label="${title}" data-style="${id}" transform="rotate(${ANGLES[id]})">
      <rect x="-18" y="-58" width="36" height="22" rx="3" fill="transparent"/><text y="-41" text-anchor="middle">${short}</text></g>`).join("");
  $("dial").innerHTML = `<defs>${CAP}<linearGradient id="rim" x1="0" x2="1"><stop offset="0" stop-color="#9c9d99"/><stop offset=".5" stop-color="#e9e9e6"/><stop offset="1" stop-color="#8d8e8a"/></linearGradient></defs>
    <g id="dialrot" style="transform:rotate(${-ANGLES[s.style]}deg)">
      <circle r="61" fill="url(#rim)"/>${knurl(61, 55.5, 90, "rgba(0,0,0,.45)")}
      <circle r="55" fill="url(#capg)" stroke="#7d7e7a"/>
      <circle r="36" fill="none" stroke="rgba(0,0,0,.18)"/>
      ${labels}
      <circle r="8" fill="none" stroke="rgba(0,0,0,.22)"/>
    </g>`;
}

function drawPlate() {
  drawDial();
  const on = s.style === "35mm";
  $("win").textContent = on ? s.frame : "–";
  $("win").setAttribute("aria-label", on ? `Frame number ${s.frame}` : "No frame number");
  for (const b of document.querySelectorAll(".counter [data-frame]")) b.disabled = !on;
  const a = accepted().length;
  $("save").disabled = a === 0 || saving;
  $("save").classList.toggle("busy", saving);
  $("savecap").textContent = saving ? "Saving" : a > 1 ? `Save ${a}` : "Save";
  $("save").setAttribute("aria-label", a > 1 ? `Save ${a} JPEGs` : "Save the JPEG");
}

// The screen
const canvas = document.createElement("canvas");
let source = { key: null };
let previewing = null;
let again = false;

function status(text) { $("foot").innerHTML = text; }

// The selected photo, upright, at most `long` px on its long edge.
async function sourceFor(f, long) {
  const key = `${f.id}:${long}`;
  if (source.key === key) return source;
  const bitmap = await createImageBitmap(f.file);
  const k = Math.min(1, long / Math.max(bitmap.width, bitmap.height));
  const w = Math.max(1, Math.round(bitmap.width * k)), h = Math.max(1, Math.round(bitmap.height * k));
  const c = document.createElement("canvas");
  c.width = w;
  c.height = h;
  const g = c.getContext("2d");
  g.imageSmoothingQuality = "high";
  g.drawImage(bitmap, 0, 0, w, h);
  bitmap.close();
  source = { key, w, h, canvas: c, rgba: g.getImageData(0, 0, w, h).data };
  return source;
}
const previewLong = () => Math.round(Math.min(1800, Math.max(640, $("view").clientWidth * devicePixelRatio)));

function drawScreen() {
  const f = roll[sel];
  const style = STYLES.find((x) => x[0] === s.style)[1];
  $("status").innerHTML = cropping
    ? `<span><b>Crop</b> · ${esc(f.name)}</span><span>${sel + 1} / ${roll.length}</span>`
    : f
    ? `<span><b>${esc(style)}</b>${s.style === "35mm" ? ` · ${esc(s.custom ? s.customText.trim() || "No edge text" : film().name)}` : ""}</span><span>${sel + 1} / ${roll.length}</span>`
    : `<span><b>${esc(style)}</b></span><span>No photos</span>`;
  const view = $("view");
  if (!f) {
    view.innerHTML = `<div class="refusal"><b>No photos loaded</b><span>Turn the Load knob, or drop JPEGs anywhere on the page.</span><label for="files">Choose JPEGs</label></div>`;
    status("");
    return;
  }
  if (cropping) {
    canvas.style.boxShadow = "";
    if (!view.contains(canvas)) view.replaceChildren(canvas);
    drawCrop();
    return;
  }
  canvas.style.width = canvas.style.height = "";
  canvas.classList.remove("cropping");
  if (!fits(f)) {
    view.innerHTML = `<div class="refusal"><b>${esc(f.name)} is ${esc(named(...sizeOf(f)))}</b><span>A 35mm strip needs a 3:2 photo (full frame) or a 3:4 photo (half frame), so this one is skipped. Crop it, or choose Solid, Keyline or 120, which fit any photo.</span><button type="button" data-crop-to="3:2">Crop to 3:2</button></div>`;
    status("");
    return;
  }
  if (!view.contains(canvas)) view.replaceChildren(canvas);
  preview();
}

// A soft light under the print when its outer edge would sink into the
// black screen (a 120 or 35mm frame, a dark mat), as the macOS app's
// LightTable.swift: it comes on below a WCAG contrast of 1.5.
const SCREEN = "#000000";
function luminance(hex) {
  const v = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  return 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2];
}
const contrast = (a, b) => { const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
function lightTable() {
  const edge = s.style === "solid" || s.style === "keyline" ? s.color : s.instagram ? "#ffffff" : "#000000";
  return contrast(edge, SCREEN) < 1.5 ? "0 0 36px 14px rgba(232, 222, 200, .13)" : "";
}

// One preview at a time; settings changed meanwhile draw once it's done.
async function preview() {
  if (previewing) { again = true; return; }
  const f = roll[sel];
  if (!f || !fits(f) || cropping) return;
  const view = $("view");
  view.classList.add("loading");
  previewing = (async () => {
    try {
      const src = await sourceFor(f, previewLong());
      const edit = Crop.applyRgba(src.rgba, src.w, src.h, f.crop, f.turns);
      const rgba = edit.rgba === src.rgba ? src.rgba.slice() : edit.rgba;
      const [w0, h0] = sizeOf(f);
      const settings = settingsJson(f);
      const [img, size] = await Promise.all([
        previews("preview", { rgba, w: edit.width, h: edit.height, settings, frame: frameOf(f) }, [rgba.buffer]),
        previews("size", { w: w0, h: h0, settings }),
      ]);
      if (roll[sel] !== f || cropping) return;
      canvas.width = img.width;
      canvas.height = img.height;
      canvas.getContext("2d").putImageData(new ImageData(new Uint8ClampedArray(img.bytes.buffer), img.width, img.height), 0, 0);
      canvas.style.boxShadow = lightTable();
      const [w, h, pw] = size;
      const up = pw > Math.max(w0, h0) ? ` · enlarged from ${w0} × ${h0}` : "";
      const left = `${esc(f.name)}${s.style === "35mm" ? ` · frame ${frameOf(f)}` : ""}`;
      if (!saving) status(`<span>${left}</span><span>${w} × ${h} px · quality ${s.quality}${up}</span>`);
    } catch (e) {
      toast(`Couldn't draw ${f.name}: ${e.message}`);
    }
  })();
  await previewing;
  previewing = null;
  view.classList.remove("loading");
  if (again) { again = false; preview(); }
}

// Cropping: the whole photo, straightened and turned, under the crop
// rectangle, as the editor's crop mode (web/crop-editor.js) draws it.
let cropView = null; // { r, scale, dpr } of the last drawing
let drag = null;

function startCrop(aspect) {
  const f = roll[sel];
  if (!f) return;
  cropping = { f, session: new Crop.Session(f.crop, f.w, f.h, f.turns) };
  if (aspect) cropping.session.choose(aspect);
  commitCrop();
  menu = "crop";
  refresh();
}
function commitCrop() {
  const { f, session } = cropping;
  f.crop = session.committed();
  f.turns = session.rotation;
  thumbOf(f);
}
function endCrop() {
  if (!cropping) return;
  commitCrop();
  cropping = null;
  drag = null;
  menu = null;
  refresh();
}
function cropChanged() {
  commitCrop();
  drawScreen();
  drawCropFoot();
  drawPlate();
}
function drawCropFoot() {
  const [w, h] = sizeOf(cropping.f);
  const ok = s.style !== "35mm" || format(w, h);
  status(`<span>Drag the corners, or the frame to move it</span><span>${w} × ${h} px${ok ? "" : " · not 3:2 or 3:4"}</span>`);
}

async function drawCrop() {
  const { f, session: c } = cropping;
  const src = await sourceFor(f, previewLong());
  if (!cropping || cropping.f !== f) return;
  const view = $("view"), dpr = devicePixelRatio;
  const maxW = Math.max(200, view.clientWidth - 36), maxH = Math.min(innerHeight * 0.52, 520);
  const p = c.photo, pad = 14;
  const scale = Math.min((maxW - 2 * pad) / p.width, (maxH - 2 * pad) / p.height) * dpr;
  canvas.width = Math.round(p.width * scale + 2 * pad * dpr);
  canvas.height = Math.round(p.height * scale + 2 * pad * dpr);
  canvas.style.width = `${canvas.width / dpr}px`;
  canvas.style.height = `${canvas.height / dpr}px`;
  canvas.classList.add("cropping");
  const r = { x: pad * dpr, y: pad * dpr, width: p.width * scale, height: p.height * scale };
  cropView = { r, scale, dpr };
  const ctx = canvas.getContext("2d");
  ctx.clearRect(0, 0, canvas.width, canvas.height);
  Crop.paint(ctx, src.canvas, r, Crop.presentation(c.settings, c.rotation, src.w, src.h, true));
  const sh = c.shown, box = { x: r.x + sh.x * scale, y: r.y + sh.y * scale, width: sh.width * scale, height: sh.height * scale };
  const polygon = Crop.corners({ x: 0, y: 0, ...p }).map((q) => Crop.turn(q, c.settings.angle, { x: p.width / 2, y: p.height / 2 })).map((q) => ({ x: r.x + q.x * scale, y: r.y + q.y * scale }));
  ctx.beginPath();
  polygon.forEach((q, i) => (i ? ctx.lineTo(q.x, q.y) : ctx.moveTo(q.x, q.y)));
  ctx.closePath();
  ctx.rect(box.x, box.y, box.width, box.height);
  ctx.fillStyle = "rgba(0,0,0,.6)";
  ctx.fill("evenodd");
  const lines = c.intended ? 9 : drag ? 3 : 0;
  ctx.strokeStyle = "rgba(255,255,255,.5)";
  ctx.lineWidth = 0.5 * dpr;
  ctx.beginPath();
  for (let i = 1; i < lines; i++) {
    const x = box.x + (box.width * i) / lines, y = box.y + (box.height * i) / lines;
    ctx.moveTo(x, box.y); ctx.lineTo(x, box.y + box.height); ctx.moveTo(box.x, y); ctx.lineTo(box.x + box.width, y);
  }
  ctx.stroke();
  ctx.strokeStyle = "#fff";
  ctx.lineWidth = dpr;
  ctx.strokeRect(box.x, box.y, box.width, box.height);
  const length = Math.min(20 * dpr, box.width / 2, box.height / 2);
  ctx.lineWidth = 3 * dpr;
  ctx.beginPath();
  for (const [x, y, dx, dy] of [[box.x, box.y, 1, 1], [box.x + box.width, box.y, -1, 1], [box.x, box.y + box.height, 1, -1], [box.x + box.width, box.y + box.height, -1, -1]]) {
    ctx.moveTo(x + dx * length, y); ctx.lineTo(x, y); ctx.lineTo(x, y + dy * length);
  }
  ctx.stroke();
  // Red index marks at the frame's middle, as on the dial.
  ctx.fillStyle = "#d0021b";
  ctx.fillRect(box.x + box.width / 2 - dpr, box.y - 6 * dpr, 2 * dpr, 6 * dpr);
  drawCropFoot();
}

// Canvas pixels under a pointer event.
function canvasPoint(ev) {
  const b = canvas.getBoundingClientRect();
  return { x: ((ev.clientX - b.left) * canvas.width) / b.width, y: ((ev.clientY - b.top) * canvas.height) / b.height };
}
function cropHandle(ev) {
  const { r, scale, dpr } = cropView, sh = cropping.session.shown, p = canvasPoint(ev);
  const box = { x: (r.x + sh.x * scale) / dpr, y: (r.y + sh.y * scale) / dpr, width: (sh.width * scale) / dpr, height: (sh.height * scale) / dpr };
  return Crop.handleAt({ x: p.x / dpr, y: p.y / dpr }, box, ev.pointerType === "touch");
}
const cursorFor = (h) => (!h ? "" : !h[0] && !h[1] ? "grab" : !h[0] ? "ns-resize" : !h[1] ? "ew-resize" : h[0] === h[1] ? "nwse-resize" : "nesw-resize");
canvas.addEventListener("pointerdown", (ev) => {
  if (!cropping || !cropView || drag || ev.button !== 0) return;
  const h = cropHandle(ev);
  if (!h) return;
  ev.preventDefault();
  canvas.setPointerCapture(ev.pointerId);
  drag = { handle: h, start: cropping.session.shown, at: canvasPoint(ev), id: ev.pointerId };
  canvas.style.cursor = h.some(Boolean) ? cursorFor(h) : "grabbing";
});
canvas.addEventListener("pointermove", (ev) => {
  if (!cropping || !cropView) return;
  if (!drag) { canvas.style.cursor = cursorFor(cropHandle(ev)); return; }
  if (ev.pointerId !== drag.id) return;
  const c = cropping.session, { scale, dpr } = cropView, p = canvasPoint(ev);
  const dx = (p.x - drag.at.x) / scale, dy = (p.y - drag.at.y) / scale;
  const { start, handle: h } = drag, angle = c.settings.angle, bounds = Crop.bounds(c.photo, angle);
  if (!h.some(Boolean)) {
    const across = Crop.constrain(start, Crop.move(start, dx, 0, bounds), angle, c.photo);
    c.shown = Crop.constrain(across, Crop.move(across, 0, dy, bounds), angle, c.photo);
  } else {
    const edge = { x: (h[0] < 0 ? start.x : start.x + start.width) + dx, y: (h[1] < 0 ? start.y : start.y + start.height) + dy };
    c.shown = Crop.constrain(start, Crop.resize(start, h, edge, c.ratio, bounds, (40 * dpr) / scale), angle, c.photo);
  }
  cropChanged();
});
for (const type of ["pointerup", "pointercancel", "lostpointercapture"]) {
  canvas.addEventListener(type, () => { if (!drag) return; drag = null; canvas.style.cursor = ""; if (cropping) cropChanged(); });
}

// The roll's picture of a photo, cropped and turned.
function thumbOf(f) {
  const g = Crop.presentation(f.crop, f.turns, f.still.width, f.still.height);
  const t = f.thumb ?? document.createElement("canvas");
  t.height = 160;
  t.width = Math.max(1, Math.round((160 * g.width) / g.height));
  const ctx = t.getContext("2d");
  ctx.clearRect(0, 0, t.width, t.height);
  Crop.paint(ctx, f.still, { x: 0, y: 0, width: t.width, height: t.height }, g);
  f.thumb = t;
}

// The menu
function rows() {
  const r = [["Border"]];
  const colour = (c) => MATS.find((m) => m[0] === c)?.[1] ?? c;
  if (s.style === "solid" || s.style === "keyline") {
    r.push({ k: "width", label: "Mat width", val: pct(s.width), type: "range", min: 0, max: 0.15, step: 0.005, fmt: pct });
    r.push({ k: "color", label: "Mat colour", val: colour(s.color), sw: s.color, type: "list", opts: MATS.map(([c, n]) => [c, n, c]) });
    if (s.style === "keyline") r.push({ k: "lineColor", label: "Line colour", val: colour(s.lineColor), sw: s.lineColor, type: "list", opts: MATS.map(([c, n]) => [c, n, c]) });
  } else if (s.style === "film") {
    r.push({ k: "filmWidth", label: "Black margin", val: pct(s.filmWidth), type: "range", min: 0, max: 0.15, step: 0.005, fmt: pct, hint: "A scanned medium-format frame with its rough black edge. Fits any photo." });
  } else {
    r.push({ k: "edge", label: "Edge print", val: s.custom ? "Custom text" : film().name, type: "films" });
    if (s.custom) {
      r.push({ k: "customText", label: "Edge text", val: s.customText.trim() || "None", type: "text", hint: "Printed along the top edge in capitals, as on real film. Leave it empty for frame numbers only." });
      r.push({ k: "customKind", label: "Film type", val: KINDS[s.customKind], type: "list", opts: Object.entries(KINDS), hint: "Sets the film's colour and its ink: amber on colour negative, yellow on slide, grey on black and white." });
    }
    r.push({ k: "frame", label: "Frame number", val: batch() && s.countUp ? `${s.frame}–${s.frame + accepted().length - 1}` : String(s.frame), type: "frame" });
    if (batch()) r.push({ k: "countUp", label: "Count up across photos", type: "toggle" });
  }
  const f = roll[sel];
  if (f) {
    r.push([roll.length > 1 ? `This photo · ${f.name}` : "This photo"]);
    r.push({ k: "crop", label: "Crop and straighten", val: cropLabel(f), type: "crop" });
    r.push({ type: "turn" });
    if (edited(f)) r.push({ type: "unedit" });
  }
  r.push(["Output"]);
  r.push({ k: "longEdge", label: "Long edge", val: `${s.longEdge} px`, type: "edge" });
  r.push({ k: "quality", label: "JPEG quality", val: String(s.quality), type: "range", min: 60, max: 100, step: 1, fmt: String });
  r.push({ k: "instagram", label: "Pad to 3:4 for Instagram", type: "toggle" });
  r.push({ label: "Camera data (EXIF)", val: "Kept", type: "static" });
  return r;
}

function cropLabel(f) {
  const cropped = f.crop.x !== 0 || f.crop.y !== 0 || f.crop.width !== 1 || f.crop.height !== 1;
  const parts = [cropped ? named(...sizeOf(f)) : "", f.crop.angle ? `${f.crop.angle.toFixed(1)}°` : ""].filter(Boolean);
  return parts.join(" · ") || "None";
}
const CROP_ASPECTS = [["original", "Original"], ["freeform", "Free"], ["3:2", "3:2 · 35mm"], ["4:3", "4:3 · half frame"], ["square", "Square"], ["5:4", "5:4"], ["7:5", "7:5"], ["16:9", "16:9"]];

function drawCropMenu() {
  const { f, session: c } = cropping;
  const st = c.settings;
  const chip = (on, attrs, label, disabled = false) => `<button class="chip" aria-pressed="${on}" ${attrs}${disabled ? " disabled" : ""}>${label}</button>`;
  $("mhead").innerHTML = `<button class="backbtn" data-crop-done aria-label="Done cropping">‹</button><span class="t">Crop</span><button class="done" data-crop-done>Done</button>`;
  const fixed = ["freeform", "square"].includes(st.aspect);
  $("mlist").innerHTML = `<div class="sect">Shape</div>
    <div class="chips">${CROP_ASPECTS.map(([id, n]) => chip(st.aspect === id, `data-aspect="${id}"`, n)).join("")}</div>
    <div class="chips">${chip(!c.portrait, `data-orient="landscape"`, "Landscape", fixed)}${chip(c.portrait, `data-orient="portrait"`, "Portrait", fixed)}</div>
    <div class="sect">Straighten</div>
    <div class="editor"><div class="big" id="anglev">${st.angle.toFixed(1)}°</div>
      <input type="range" data-angle min="-45" max="45" step="0.1" value="${st.angle}" aria-label="Straighten, in degrees">
      <div class="chips center">${chip(false, "data-level", "Level", !st.angle)}</div></div>
    <div class="sect">Turn</div>
    <div class="chips">${chip(false, 'data-turn="-1"', "↺ Turn left")}${chip(false, 'data-turn="1"', "↻ Turn right")}</div>
    <div class="editor"><button class="chip" data-crop-reset${edited(f) ? "" : " disabled"}>Reset this photo</button>
      <p class="hint">Only ${roll.length > 1 ? "this photo is" : "the photo is"} cropped and turned; the border and output settings stay the same for every photo.</p></div>`;
}

const choice = (on, attrs, label) => `<button class="item${on ? " sel" : ""}" ${attrs}><span>${label}</span><span class="v">${on ? "●" : ""}</span></button>`;

function drawMenu() {
  if (cropping) { drawCropMenu(); return; }
  const all = rows();
  const it = menu && all.find((x) => x.k === menu);
  const head = $("mhead"), list = $("mlist");
  if (!it) {
    menu = null;
    head.innerHTML = `<span class="t">Settings</span>`;
    list.innerHTML = all.map((x) => Array.isArray(x) ? `<div class="sect">${x[0]}</div>`
      : x.type === "toggle" ? `<button class="item" data-toggle="${x.k}" role="switch" aria-checked="${!!s[x.k]}"><span>${x.label}</span><span class="tog${s[x.k] ? " on" : ""}"></span></button>`
      : x.type === "static" ? `<div class="item static"><span>${x.label}</span><span class="v">${x.val}</span></div>`
      : x.type === "turn" ? `<div class="item static"><span>Turn</span><span class="turns"><button class="mini" data-turn="-1" aria-label="Turn left">↺</button><button class="mini" data-turn="1" aria-label="Turn right">↻</button></span></div>`
      : x.type === "unedit" ? `<button class="item" data-unedit><span>Undo crop and turns</span></button>`
      : `<button class="item" data-open="${x.k}"><span>${x.label}</span><span class="v">${x.sw ? `<span class="sw" style="background:${x.sw}"></span>` : ""}${esc(x.val)}</span><span class="chev">›</span></button>`).join("");
    return;
  }
  head.innerHTML = `<button class="backbtn" data-back aria-label="Back to settings">‹</button><span class="t">${it.label}</span>`;
  const hint = it.hint ? `<p class="hint">${it.hint}</p>` : "";
  if (it.type === "list") {
    list.innerHTML = it.opts.map(([v, n, sw]) => choice(s[it.k] === v, `data-set="${esc(v)}"`, `${sw ? `<span class="sw" style="background:${sw}"></span>` : ""}${esc(n)}`)).join("") + (hint ? `<div class="editor">${hint}</div>` : "");
  } else if (it.type === "films") {
    list.innerHTML = choice(s.custom, `data-film="custom"`, "Custom text") +
      films.map((f) => choice(!s.custom && s.film === f.id, `data-film="${esc(f.id)}"`, esc(f.name))).join("");
    list.querySelector(".sel")?.scrollIntoView({ block: "center" });
  } else if (it.type === "range") {
    list.innerHTML = `<div class="editor"><div class="big" id="bigv">${it.fmt(s[it.k])}</div><input type="range" data-range="${it.k}" min="${it.min}" max="${it.max}" step="${it.step}" value="${s[it.k]}" aria-label="${it.label}">${hint}</div>`;
  } else if (it.type === "text") {
    list.innerHTML = `<div class="editor"><input type="text" data-text="customText" maxlength="28" value="${esc(s.customText)}" aria-label="Edge text" placeholder="NEGS 400" autocapitalize="characters" spellcheck="false">${hint}</div>`;
    list.querySelector("input").focus();
  } else if (it.type === "frame") {
    const n = accepted().length;
    list.innerHTML = `<div class="editor"><div class="steps"><button data-frame="-1" aria-label="Lower">−</button><div class="big">${s.frame}${batch() && s.countUp ? `<small> to ${s.frame + n - 1}</small>` : ""}</div><button data-frame="1" aria-label="Raise">+</button></div>
      <p class="hint">${batch()
        ? s.countUp ? `The first photo gets ${s.frame}, the next ${s.frame + 1}, and so on, in the roll's order. Skipped photos don't use a number.` : `Every photo gets ${s.frame}.`
        : "Printed beside the frame, with the A of the half frame after it."}</p></div>`;
  } else if (it.type === "edge") {
    list.innerHTML = EDGES.map((v) => choice(s.longEdge === v, `data-edge="${v}"`, `${v} px${v === 1080 ? " · Instagram" : ""}`)).join("") +
      `<div class="editor"><input type="number" data-edge-input min="320" max="12000" step="1" value="${s.longEdge}" aria-label="Long edge in pixels" inputmode="numeric"><p class="hint">The finished JPEG's long edge, border included. Smaller photos are enlarged to it.</p></div>`;
  }
}

// The roll
function drawRoll() {
  const words = edgeText();
  const el = $("roll");
  el.innerHTML = roll.map((f, i) => {
    const ok = fits(f), n = ok && s.style === "35mm" ? frameOf(f) : null;
    return `<button class="frame${ok ? "" : " out"}" data-i="${i}" aria-pressed="${i === sel}" aria-label="${esc(f.name)}${ok ? "" : ", skipped"}">
      ${s.style === "35mm" && i % 2 === 0 && words ? `<span class="words">${esc(words)}</span>` : ""}
      <span class="num">${n !== null ? `<span>${n}</span><span>▸ ${n}A</span>` : `<span>${esc(f.name)}</span>`}</span>
      ${ok ? "" : `<span class="tag">${esc(named(...sizeOf(f)))}<br>skipped</span>`}
      <span class="x" data-x="${i}" aria-hidden="true" title="Remove">×</span>
    </button>`;
  }).join("") + `<div class="add"><label for="files">+<br>Load</label></div>`;
  el.querySelectorAll(".frame").forEach((b, i) => b.prepend(roll[i].thumb));
  const a = accepted().length, skip = roll.length - a;
  $("rollhead").innerHTML = roll.length
    ? `<span><b>${roll.length}</b> photo${roll.length === 1 ? "" : "s"} loaded</span>` + (skip ? `<span><b>${skip}</b> skipped: not 3:2 or 3:4</span>` : "") +
      `<span>Every photo gets the same border${s.style === "35mm" && a > 1 ? (s.countUp ? "; the frame numbers count up" : " and frame number") : ""}.</span>`
    : "";
}

function refresh() {
  remember();
  drawPlate();
  drawScreen();
  drawMenu();
  drawRoll();
}

// Loading photos
async function load(list) {
  const files = [...list].filter((f) => f.type === "image/jpeg" || /\.jpe?g$/i.test(f.name))
    .sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
  if (!files.length) return toast("Only JPEGs, please.");
  const first = roll.length;
  let failed = 0;
  for (const [i, file] of files.entries()) {
    status(`<span>Loading ${i + 1} of ${files.length}…</span>`);
    try {
      const bitmap = await createImageBitmap(file);
      // A small upright copy, for the roll in any crop or turn.
      const k = Math.min(1, 480 / Math.max(bitmap.width, bitmap.height));
      const still = document.createElement("canvas");
      still.width = Math.max(1, Math.round(bitmap.width * k));
      still.height = Math.max(1, Math.round(bitmap.height * k));
      const g = still.getContext("2d");
      g.imageSmoothingQuality = "high";
      g.drawImage(bitmap, 0, 0, still.width, still.height);
      const f = { id: nextId++, file, name: file.name, w: bitmap.width, h: bitmap.height, crop: Crop.defaults(), turns: 0, still };
      thumbOf(f);
      roll.push(f);
      bitmap.close();
    } catch {
      failed++;
    }
  }
  if (failed) toast(`Couldn't read ${failed} of the files.`);
  if (roll.length > first) sel = first;
  refresh();
}

// Saving
function outName(f, taken) {
  const base = f.name.replace(/\.[^.]+$/, "");
  let name = `${base} border.jpg`;
  for (let n = 2; taken.has(name); n++) name = `${base} border ${n}.jpg`;
  taken.add(name);
  return name;
}

function download(blob, name) {
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = name;
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 60_000);
}

async function save() {
  const list = accepted();
  if (!list.length || saving) return;
  saving = true;
  drawPlate();
  if (cropping) endCrop();
  const frames = list.map(frameOf);
  const run = engine();
  const out = [];
  const taken = new Set();
  try {
    for (const [i, f] of list.entries()) {
      status(`<span>Saving ${i + 1} of ${list.length}: ${esc(f.name)}…</span>`);
      const bytes = new Uint8Array(await f.file.arrayBuffer());
      const r = await run("export", { bytes, settings: settingsJson(f), frame: frames[i], edit: editJson(f) }, [bytes.buffer]);
      out.push({ name: outName(f, taken), data: r.bytes });
    }
  } catch (e) {
    toast(`Couldn't save: ${e.message}`);
    return;
  } finally {
    run.close();
    saving = false;
    drawPlate();
    drawScreen();
  }
  const files = out.map(({ name, data }) => new File([data], name, { type: "image/jpeg" }));
  // Phones save photos through the share sheet, which needs a fresh tap.
  if (matchMedia("(pointer: coarse)").matches && navigator.canShare?.({ files })) {
    toast(`${files.length === 1 ? "Your JPEG is" : `${files.length} JPEGs are`} ready.`, "Save to Photos", () => navigator.share({ files }).catch(() => {}));
  } else if (files.length === 1) {
    download(files[0], files[0].name);
  } else {
    download(zip(out), "Film Borders.zip");
  }
}

// Toasts
let toastTimer;
function toast(message, action, onAction) {
  const t = $("toast");
  t.replaceChildren(Object.assign(document.createElement("span"), { textContent: message }));
  if (action) {
    const b = Object.assign(document.createElement("button"), { textContent: action });
    b.onclick = () => { t.hidden = true; onAction(); };
    t.append(b);
  }
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (t.hidden = true), action ? 20_000 : 5000);
}

// Events
function setStyle(id) { s.style = id; menu = null; refresh(); }
$("dial").addEventListener("click", (e) => {
  const g = e.target.closest("[data-style]");
  const ids = STYLES.map((x) => x[0]);
  setStyle(g ? g.dataset.style : ids[(ids.indexOf(s.style) + 1) % ids.length]);
});
$("dial").addEventListener("keydown", (e) => {
  const ids = STYLES.map((x) => x[0]);
  let i = ids.indexOf(s.style);
  if (e.key === "ArrowRight" || e.key === "ArrowDown") i = (i + 1) % ids.length;
  else if (e.key === "ArrowLeft" || e.key === "ArrowUp") i = (i + ids.length - 1) % ids.length;
  else return;
  e.preventDefault();
  setStyle(ids[i]);
  $("dial").querySelector(`[data-style="${ids[i]}"]`).focus();
});
document.addEventListener("click", (e) => {
  const b = e.target.closest("[data-frame]");
  if (!b || b.disabled) return;
  s.frame = Math.max(0, Math.min(99, s.frame + Number(b.dataset.frame)));
  refresh();
});
$("mhead").addEventListener("click", (e) => {
  if (e.target.closest("[data-back]")) { const from = menu; menu = null; drawMenu(); $("mlist").querySelector(`[data-open="${from}"]`)?.focus(); }
});
function turnPhoto(n) {
  if (cropping) { cropping.session.rotate(n); cropChanged(); drawCropMenu(); return; }
  const f = roll[sel];
  if (!f) return;
  f.turns = Crop.turns(f.turns + n);
  thumbOf(f);
  refresh();
}
$("mhead").addEventListener("click", (e) => { if (e.target.closest("[data-crop-done]")) endCrop(); });
$("view").addEventListener("click", (e) => { const b = e.target.closest("[data-crop-to]"); if (b) startCrop(b.dataset.cropTo); });
$("mlist").addEventListener("click", (e) => {
  const b = e.target.closest("button");
  if (!b || b.disabled) return;
  const d = b.dataset;
  if (d.turn) { turnPhoto(Number(d.turn)); return; }
  if (cropping) {
    const c = cropping.session;
    if (d.aspect) c.choose(d.aspect);
    else if (d.orient) c.orient(d.orient === "portrait");
    else if ("level" in d) { c.straighten(0); c.intended = null; }
    else if ("cropReset" in d) c.reset();
    else return;
    cropChanged();
    drawCropMenu();
    return;
  }
  if (d.open === "crop") { startCrop(); return; }
  if ("unedit" in d) { const f = roll[sel]; f.crop = Crop.defaults(); f.turns = 0; thumbOf(f); refresh(); return; }
  if (d.open) { menu = d.open; drawMenu(); $("mlist").querySelector("button, input")?.focus(); return; }
  if (d.toggle) { s[d.toggle] = !s[d.toggle]; refresh(); $("mlist").querySelector(`[data-toggle="${d.toggle}"]`)?.focus(); return; }
  if (d.set !== undefined) s[menu] = d.set;
  else if (d.film) { s.custom = d.film === "custom"; if (!s.custom) s.film = d.film; }
  else if (d.edge) s.longEdge = Number(d.edge);
  else return;
  const back = !(d.film === "custom");
  if (back) menu = null; else menu = "customText";
  refresh();
});
let inputTimer;
$("mlist").addEventListener("input", (e) => {
  const t = e.target;
  if ("angle" in t.dataset && cropping) {
    cropping.session.straighten(Number(t.value));
    $("anglev").textContent = `${cropping.session.settings.angle.toFixed(1)}°`;
    cropChanged();
    return;
  }
  if (t.dataset.range) {
    const it = rows().find((x) => x.k === t.dataset.range);
    s[it.k] = Number(t.value);
    $("bigv").textContent = it.fmt(s[it.k]);
  } else if (t.dataset.text) {
    s.customText = t.value;
    drawRoll();
  } else if ("edgeInput" in t.dataset) {
    const v = Math.round(Number(t.value));
    if (!(v >= 320 && v <= 12000)) return;
    s.longEdge = v;
  } else return;
  remember();
  clearTimeout(inputTimer);
  inputTimer = setTimeout(() => { drawScreen(); drawPlate(); }, 60);
});
$("mlist").addEventListener("change", (e) => {
  if ("angle" in e.target.dataset && cropping) { cropping.session.intended = null; cropChanged(); drawCropMenu(); }
});
addEventListener("keydown", (e) => {
  if (!cropping) return;
  if (e.key === "Escape" || (e.key === "Enter" && !e.target.matches("input, button"))) { e.preventDefault(); endCrop(); }
});
$("mlist").addEventListener("keydown", (e) => { if (e.key === "Enter" && e.target.matches("input[type=text],input[type=number]")) { menu = null; refresh(); } });
$("roll").addEventListener("click", (e) => {
  const x = e.target.closest("[data-x]");
  if (x) {
    if (cropping) { cropping = null; drag = null; menu = null; }
    roll.splice(Number(x.dataset.x), 1);
    sel = Math.max(0, Math.min(sel, roll.length - 1));
    refresh();
    return;
  }
  const b = e.target.closest(".frame");
  if (!b) return;
  if (cropping) { commitCrop(); cropping = null; drag = null; menu = null; }
  sel = Number(b.dataset.i);
  refresh();
});
$("roll").addEventListener("keydown", (e) => {
  const b = e.target.closest(".frame");
  if (!b || !(e.key === "Delete" || e.key === "Backspace")) return;
  roll.splice(Number(b.dataset.i), 1);
  sel = Math.max(0, Math.min(sel, roll.length - 1));
  refresh();
});
$("save").addEventListener("click", save);
$("files").addEventListener("change", (e) => { load(e.target.files); e.target.value = ""; });
let depth = 0;
addEventListener("dragenter", (e) => { if (![...e.dataTransfer.types].includes("Files")) return; e.preventDefault(); depth++; $("drop").hidden = false; });
addEventListener("dragleave", () => { if (--depth <= 0) { depth = 0; $("drop").hidden = true; } });
addEventListener("dragover", (e) => e.preventDefault());
addEventListener("drop", (e) => { e.preventDefault(); depth = 0; $("drop").hidden = true; if (e.dataTransfer.files.length) load(e.dataTransfer.files); });
let resizeTimer;
addEventListener("resize", () => { clearTimeout(resizeTimer); resizeTimer = setTimeout(() => roll.length && (cropping ? drawCrop() : preview()), 250); });

// The films with an edge print (films.json, written by build.sh).
fetch(new URL("films.json", import.meta.url)).then((r) => r.json()).then((list) => { films = list; refresh(); }).catch(() => {});
refresh();
