// What the presets' page checks share (presets.mjs, preset-chooser*.mjs):
// globals defined in the page. A new tab needs them again.
export const helpers = `
  globalThis.wait = (ms) => new Promise((r) => setTimeout(r, ms));
  globalThis.$ = (id) => document.getElementById(id);
  globalThis.until = async (f, ms = 60000) => { for (const end = Date.now() + ms; Date.now() < end; await wait(25)) { const v = await f(); if (v) return v; } return false; };
  // Developed, rendered, and Match camera brightness solved: the match of a
  // newly developed or reset photograph ends after the first render, and
  // writes the Prep exposure into the edit (its render hides an error message).
  globalThis.settled = () => { const s = negs.source(), m = negs.match(); return !!(s && s.current && !s.busy && negs.idle() && !m.pending && !m.solving && !negs.presetBusy() && !document.querySelector("#busy.on")); };
  globalThis.settle = async () => until(async () => { if (!settled()) return false; await wait(80); return settled(); }, 120000);
  globalThis.engineReady = () => until(() => $("engine-info").textContent.includes("·"));
  // Sample photographs fetched (the picker's own catalog.json isn't one).
  globalThis.samples = () => performance.getEntriesByType("resource").filter((r) => r.name.includes("/sample/") && !r.name.endsWith(".json")).map((r) => r.name.split("/").at(-1));
  globalThis.msg = () => !$("message").hidden && $("message").textContent;
  // Every message shown, as a slow engine's frames may hide one before a check reads it.
  globalThis.messages = [];
  new MutationObserver(() => !$("message").hidden && messages.push($("message").textContent)).observe($("message"), { childList: true, characterData: true, subtree: true, attributes: true });
  globalThis.choose = (select, value) => { select.value = value; select.dispatchEvent(new Event("change")); };
  globalThis.ctl = (label) => [...document.querySelectorAll(".ctl.choice")].find((r) => r.querySelector("label span")?.textContent === label);
  globalThis.importFile = (name, text) => { const dt = new DataTransfer(); dt.items.add(new File([text], name, { type: "application/json" })); $("preset-file").files = dt.files; $("preset-file").dispatchEvent(new Event("change")); };
  // Downloads made with a link's click: their names and texts.
  globalThis.downloads = [];
  const click = HTMLAnchorElement.prototype.click;
  HTMLAnchorElement.prototype.click = function () { if (this.download) { const a = this; downloads.push(fetch(a.href).then((r) => r.text()).then((text) => ({ name: a.download, text }))); return; } return click.call(this); };
  globalThis.key = (k, target = document.activeElement) => target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true }));
  // The params paths (and film, paper) at which two states differ.
  globalThis.differences = (a, b) => {
    const flat = (o, p, out) => { if (o && typeof o === "object") for (const [k, v] of Object.entries(o)) flat(v, p ? p + "." + k : k, out); else out[p] = o; return out; };
    const x = flat(a, "", {}), y = flat(b, "", {});
    // Numbers as the f32 the engine holds: a preset's apply widens them.
    const same = (p, q) => p === q || (typeof p === "number" && typeof q === "number" && Math.fround(p) === Math.fround(q));
    return Object.keys({ ...x, ...y }).filter((k) => !same(x[k], y[k]) && k !== "match.inputs").map((k) => [k, x[k] ?? null, y[k] ?? null]);
  };
`;

// The export dialog's chooser, in the page.
export const dialogHelpers = `
  globalThis.GROUPS = ["film", "lab", "scan", "white_balance", "prep", "vignette", "border"];
  globalThis.groupBox = (id) => document.querySelector('#preset-groups input[data-group-tick="' + id + '"]');
  globalThis.opener = (id) => document.querySelector('#preset-groups button[data-group-open="' + id + '"]');
  globalThis.entryBox = (entry) => document.querySelector('#preset-groups input[data-entry="' + entry + '"]');
  globalThis.restBox = (id) => document.querySelector('#preset-groups input[data-rest="' + id + '"]');
  globalThis.openGroup = (id) => { if (opener(id).getAttribute("aria-expanded") !== "true") opener(id).click(); };
  // Both buttons are for what the ticks and the name say now.
  globalThis.prepared = () => until(() => !$("download-preset").disabled && !$("copy-link").disabled && $("preset-link").value, 15000);
  globalThis.openExport = async () => { $("more").click(); $("export-preset").click(); return $("export-dialog").open; };
  globalThis.closeExport = async () => { $("export-dialog").querySelector("footer button[value=close]").click(); await wait(30); };
  // The dialog's choice made: ops [["all", on], ["group", id], ["row", group, entry], ["rest", group]].
  globalThis.tick = (ops) => {
    for (const [op, a, b] of ops) {
      if (op === "all") $(a ? "preset-all" : "preset-none").click();
      else if (op === "group") groupBox(a).click();
      else { openGroup(a); (op === "rest" ? restBox(a) : entryBox(b)).click(); }
    }
  };
  globalThis.downloadPreset = async () => {
    const count = downloads.length;
    $("download-preset").click();
    return downloads.length > count ? await downloads.at(-1) : null;
  };
`;

// Real input, as the browser makes it: a key press's default action (a button
// pressed, a form submitted, a dialog closed) happens only for these.
export function input(send) {
  const KEYS = { Enter: [13, "Enter", "\r"], Escape: [27, "Escape"], " ": [32, "Space", " "], ArrowRight: [39, "ArrowRight"], ArrowLeft: [37, "ArrowLeft"], "\\": [220, "Backslash", "\\"] };
  return {
    async press(key, modifiers = 0) {
      const [windowsVirtualKeyCode, code, text] = KEYS[key] ?? [key.toUpperCase().charCodeAt(0), "Key" + key.toUpperCase(), key];
      const event = { key, code, windowsVirtualKeyCode, modifiers };
      await send("Input.dispatchKeyEvent", { ...event, ...(text && !modifiers ? { type: "keyDown", text } : { type: "rawKeyDown" }) });
      await send("Input.dispatchKeyEvent", { ...event, type: "keyUp" });
    },
    async click({ x, y }) {
      await send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
      await send("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", clickCount: 1 });
      await send("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", clickCount: 1 });
    },
  };
}
