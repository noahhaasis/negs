// Drive the page over the DevTools protocol: node web/cdp.mjs <url> <script.js|-> [waitMs]
// Opens url in a windowed Chrome with WebGPU (as web/bench.sh), prints console
// messages, Chrome's log (WebGPU errors land there) and exceptions, then evaluates the script (an async function body)
// in the page and prints its result. A script ending in .mjs runs in Node
// instead, as its default export ({ send, evaluate, openTab }) => result, for input
// the page can't make itself, such as touches (Input.dispatchTouchEvent), and
// for going on in a new tab (openTab(url)). SHOT=<file.png> also saves a screenshot;
// VIEW=<w>x<h>[@<dpr>][m] emulates that viewport (m: a touch phone or tablet).
// The page exposes `negs` for this (web/app.js). Chrome profiles
// go in $CDP_TMP (default: the system temp dir) and are deleted when Chrome
// exits; $CHROME_FLAGS adds flags (for example --ignore-certificate-errors
// for serve.mjs --https).
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const [url, scriptFile, waitMs = "4000"] = process.argv.slice(2);
const profile = mkdtempSync(join(process.env.CDP_TMP ?? tmpdir(), "cdp-"));
const port = 9333 + Math.floor(Math.random() * 500);
const chromePath = process.env.CHROME ?? (process.platform === "darwin"
  ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : "/opt/google/chrome/chrome");
if (!existsSync(chromePath)) throw new Error(`Chrome not found: ${chromePath} (set CHROME)`);
const chrome = spawn(chromePath, [
  ...(process.platform === "linux" ? ["--ozone-platform=x11", "--enable-features=Vulkan"] : []),
  "--window-size=1440,900", `--user-data-dir=${profile}`, "--no-first-run", "--no-default-browser-check",
  "--enable-unsafe-webgpu", "--ignore-gpu-blocklist", `--remote-debugging-port=${port}`,
  ...(process.env.CHROME_FLAGS?.split(" ").filter(Boolean) ?? []), "about:blank",
], { stdio: "ignore" });
const exited = new Promise((r) => chrome.once("exit", r));
// Stops Chrome, waits for it to let go of its profile, and deletes it.
async function quit(code) {
  chrome.kill();
  await exited;
  rmSync(profile, { recursive: true, force: true });
  process.exit(code);
}
process.on("uncaughtException", (e) => { console.log(`[cdp failed] ${e.stack ?? e}`); quit(1); });
process.on("unhandledRejection", (e) => { console.log(`[cdp failed] ${e?.stack ?? e}`); quit(1); });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let targets;
for (let i = 0; i < 100; i++) {
  try { targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json(); if (targets.some((t) => t.type === "page")) break; } catch {}
  await sleep(100);
}
let ws, id = 0;
const waiting = new Map();
const received = ({ data }) => {
  const m = JSON.parse(data);
  if (m.id && waiting.has(m.id)) { waiting.get(m.id)(m); waiting.delete(m.id); }
  else if (m.method === "Runtime.consoleAPICalled") console.log(`[console.${m.params.type}]`, m.params.args.map((a) => a.value ?? a.description).join(" "));
  else if (m.method === "Log.entryAdded") console.log(`[log.${m.params.entry.level}]`, m.params.entry.text);
  else if (m.method === "Runtime.exceptionThrown") console.log("[exception]", m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text);
};
const send = (method, params = {}) => new Promise((r) => { waiting.set(++id, r); ws.send(JSON.stringify({ id, method, params })); });
const view = process.env.VIEW?.match(/^(\d+)x(\d+)(?:@([\d.]+))?(m)?$/);
// Makes `target` (from /json) the page that send and evaluate speak to.
async function connect(target) {
  ws?.close();
  ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  ws.onmessage = received;
  await send("Runtime.enable");
  await send("Page.enable");
  await send("Log.enable");
  if (view) {
    const [, width, height, dpr = "1", mobile] = view;
    await send("Emulation.setDeviceMetricsOverride", { width: +width, height: +height, deviceScaleFactor: +dpr, mobile: !!mobile });
    if (mobile) await send("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  }
}
await connect(targets.find((t) => t.type === "page"));
await send("Page.navigate", { url });
await sleep(Number(waitMs));
// Goes on in a new tab at `url`.
async function openTab(url) {
  await connect(await (await fetch(`http://127.0.0.1:${port}/json/new?about:blank`, { method: "PUT" })).json());
  await send("Page.navigate", { url });
}
// Runs an async function body in the page and returns its value.
async function evaluate(body) {
  const r = await send("Runtime.evaluate", { expression: `(async () => { ${body} })()`, awaitPromise: true, returnByValue: true });
  const failed = r.result?.exceptionDetails;
  if (failed) throw new Error(failed.exception?.description ?? failed.text);
  return r.result?.result?.value;
}
let scriptFailed = false;
if (scriptFile && scriptFile !== "-") {
  try {
    const result = scriptFile.endsWith(".mjs")
      ? await (await import(pathToFileURL(resolve(scriptFile)))).default({ send, evaluate, openTab })
      : await evaluate(readFileSync(scriptFile, "utf8"));
    console.log(JSON.stringify(result, null, 1));
  } catch (e) {
    scriptFailed = true;
    console.log(`[script failed] ${e.message}`);
  }
}
if (process.env.SHOT) {
  const shot = await send("Page.captureScreenshot", { format: "png" });
  (await import("node:fs")).writeFileSync(process.env.SHOT, Buffer.from(shot.result.data, "base64"));
}
ws.close();
await quit(scriptFailed ? 1 : 0);
