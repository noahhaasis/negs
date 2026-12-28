// The presets' menu and dialogs (docs/web-presets-design.md): one preset
// file imported and applied at a time, the edit exported as a file and a
// link, and an incoming link's dialog. No library, list or undo; Reset
// Adjustments returns to the stocks' defaults. The shared Rust importer and
// exporter (the engine's importPreset, exportPreset) read and write the
// files; app.js owns the edit and passes what this needs.
import { MAX_FILE_BYTES, LinkError, decodeLink, encodeLink, linkUrl, linkValue, nameFrom, nameProblem, stem } from "./presets.js";
import { tr } from "./i18n.mjs";
import {
  canOpen, canSave, exportArguments, groupTick, groupValue, hasRest, holdsSummary, presetChoice, rememberedGroups, setAll,
  scannerName, toggleGroup, toggleRest, toggleRow,
} from "./preset-edits.js";
import { labScanning, lutName, scannerId } from "./lab-scan.js";

export function createPresets(app) {
  const $ = (id) => document.getElementById(id);
  const menu = $("preset-menu"), more = $("more");
  const exportDialog = $("export-dialog"), incomingDialog = $("incoming-dialog");
  const items = () => [...menu.querySelectorAll("[role^=menuitem]")];
  // Applying runs one at a time; a newer one makes an older one's result stale.
  let applying = null, applies = 0;
  // The name of the preset last imported, to name an export after.
  let importedName = null;
  // A LUT export is running (one at a time).
  let lutting = false;

  const ready = () => app.ready() && !applying;

  // ---- The ⋯ menu --------------------------------------------------------------

  function openMenu(focus = 0) {
    sync();
    menu.hidden = false;
    more.setAttribute("aria-expanded", "true");
    const enabled = items().filter((b) => !b.disabled);
    (enabled.at(focus) ?? menu).focus?.();
  }
  function closeMenu(restore = true) {
    if (menu.hidden) return;
    menu.hidden = true;
    more.setAttribute("aria-expanded", "false");
    if (restore) more.focus();
  }
  more.addEventListener("click", () => (menu.hidden ? openMenu() : closeMenu()));
  more.addEventListener("keydown", (ev) => {
    if (ev.key === "ArrowDown" || ev.key === "ArrowUp") {
      ev.preventDefault();
      openMenu(ev.key === "ArrowDown" ? 0 : -1);
    }
  });
  menu.addEventListener("keydown", (ev) => {
    const enabled = items().filter((b) => !b.disabled);
    const i = enabled.indexOf(document.activeElement);
    const move = { ArrowDown: 1, ArrowUp: -1 }[ev.key];
    if (move) enabled[(i + move + enabled.length) % enabled.length]?.focus();
    else if (ev.key === "Home") enabled[0]?.focus();
    else if (ev.key === "End") enabled.at(-1)?.focus();
    else if (ev.key === "Escape") closeMenu();
    else if (ev.key === "Tab") closeMenu(false);
    else return;
    ev.preventDefault();
    ev.stopPropagation();
  });
  document.addEventListener("pointerdown", (ev) => {
    if (!menu.hidden && !$("preset-menu-anchor").contains(ev.target)) closeMenu(false);
  });
  $("import-preset").addEventListener("click", () => {
    closeMenu();
    if (!ready()) return;
    $("preset-file").value = "";
    $("preset-file").click();
  });
  $("export-preset").addEventListener("click", () => {
    closeMenu(false);
    void showExport();
  });
  $("export-lut").addEventListener("click", () => {
    closeMenu();
    void exportLut();
  });

  function sync() {
    $("preset-menu-anchor").hidden = app.cropping();
    more.disabled = !app.ready();
    for (const b of items()) b.disabled = !ready();
    $("export-lut").disabled ||= lutting;
  }

  // ---- Applying ---------------------------------------------------------------------

  // Applies preset `text` named `name`: validated and mapped by the shared
  // importer before anything changes, then the film, paper, params and the
  // preset's border (if it has one) at once, keeping what a preset doesn't
  // carry or include. With `sample`, or no photograph open, Sample 1 opens
  // with it.
  // Resolves to whether it applied.
  async function apply(text, name, { sample = false } = {}) {
    if (applying) return false;
    const apply = ++applies;
    let done;
    applying = new Promise((r) => { done = r; });
    sync();
    try {
      await app.beforeApply?.();
      // Over the edit as it is when the result arrives: an edit meanwhile
      // (a Post slider) is what the preset keeps.
      const edit = () => [JSON.stringify(app.state().params), app.state().film, app.state().paper];
      let r, current;
      do {
        current = edit();
        r = await app.call("importPreset", text, ...current);
        if (apply !== applies) return false;
      } while (edit().join("\n") !== current.join("\n"));
      // Read all of it before anything changes.
      const next = { film: r.film, paper: r.paper, params: JSON.parse(r.params), border: r.border && JSON.parse(r.border) };
      const opening = sample || !app.hasPhoto() ? app.openSample() : null;
      app.install(next);
      importedName = name;
      await opening;
      if (app.hasPhoto()) {
        try {
          await app.developed();
        } catch (e) {
          app.message(tr("Applied “{name}”, but its RAW white balance couldn’t be applied: {message}. The white balance is back to the photograph’s.", { name, message: e.message }), true);
          return true;
        }
      }
      app.message(tr("Applied “{name}”.", { name }), false, 4000);
      return true;
    } catch (e) {
      app.message(tr("Couldn’t apply “{name}”: {message}", { name, message: e.message }), true);
      return false;
    } finally {
      applying = null;
      done();
      sync();
    }
  }

  $("preset-file").addEventListener("change", async () => {
    const file = $("preset-file").files[0];
    if (!file) return;
    const name = nameFrom(stem(file.name));
    if (file.size > MAX_FILE_BYTES) {
      app.message(tr("Couldn’t apply “{name}”: the file is too large to be a preset.", { name }), true);
      return;
    }
    let text;
    try {
      text = await file.text();
    } catch (e) {
      app.message(tr("Couldn’t read “{file}”: {message}", { file: file.name, message: e.message }), true);
      return;
    }
    await apply(text, name);
  });

  // ---- Saving a file ------------------------------------------------------------------

  // Downloads `text` as `name`.json (or `filename` of `type`); a home-screen
  // app on iOS, which has no downloads, shares the file instead (as exports
  // do).
  function save(name, text, { filename = `${name}.json`, type = "application/json", what = "the preset" } = {}) {
    const file = new File([text], filename, { type });
    if (app.shareFiles() && navigator.canShare?.({ files: [file] })) {
      navigator.share({ files: [file] }).catch((e) => e.name !== "AbortError" && app.message(tr("Couldn’t save {what}: {message}", { what: tr(what), message: e.message }), true));
      return;
    }
    const a = Object.assign(document.createElement("a"), { href: URL.createObjectURL(file), download: file.name });
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 10_000);
  }

  // ---- LUT export --------------------------------------------------------------------------

  // The edit's film/paper look as desktop's Export LUT writes it
  // (spektrafilm_core::lut_export): 33³, sRGB in and out, image-independent.
  async function exportLut() {
    if (!ready() || lutting) return;
    const { film, paper, params } = app.state();
    const filename = lutName(film, paper, params);
    lutting = true;
    sync();
    app.message(tr("Exporting LUT…"));
    try {
      const text = await app.call("exportLut", film, paper, JSON.stringify(params), 33);
      save(filename, text, { filename, type: "application/octet-stream", what: "the LUT" });
      app.message(tr("Exported {filename}.", { filename }), false, 4000);
    } catch (e) {
      app.message(tr("Couldn’t export the LUT: {message}", { message: e.message }), true);
    } finally {
      lutting = false;
      sync();
    }
  }

  // ---- Export dialog --------------------------------------------------------------------

  // One copy of the edit and the border per dialog (web/preset-edits.js): the
  // ticks change what of it is saved, the file and the link are made again
  // after each, and the name changes the link only.
  let choice = null, exportText = null, exportError = "", exports = 0, links = 0, exportTimer = 0, linkTimer = 0;
  // A tick since the last link: neither button is for what the ticks say.
  let stale = false;
  // The groups' blocks in the list, by id.
  let blocks = {};
  const nameField = $("preset-name"), linkField = $("preset-link"), linkStatus = $("preset-link-status"), list = $("preset-groups");
  const finger = () => matchMedia("(pointer: coarse)").matches;

  function showExport() {
    if (!ready() || exportDialog.open) return;
    const { film, paper, params } = app.state();
    choice = presetChoice({ catalog: app.catalog(), film, paper, params, border: app.border(),
      remembered: app.remembered("presetGroups", null) });
    nameField.value = importedName ?? nameFrom(app.stockName(film) ?? film);
    buildList();
    renew(0);
    exportDialog.showModal();
    list.scrollTop = 0;
    // Not under a finger, where the keyboard would cover the list.
    if (!finger()) nameField.select();
  }

  function element(tag, properties = {}, ...children) {
    const out = Object.assign(document.createElement(tag), properties);
    out.append(...children);
    return out;
  }
  function tickRow(kind, data, title) {
    const box = element("input", { type: "checkbox" });
    Object.assign(box.dataset, data);
    const value = element("span", { className: "pg-val" });
    const words = element("span", { className: "pg-words" }, element("span", { className: "pg-title", textContent: title, title }), value);
    return element("div", { className: `pg-row ${kind}` }, element("label", { className: "pg-ck" }, box, words));
  }
  const setValue = (row, text) => Object.assign(row.querySelector(".pg-val"), { textContent: text, title: text });

  function buildList() {
    blocks = {};
    list.replaceChildren(...choice.groups.map((group) => {
      const row = tickRow("pg-group", { groupTick: group.id }, group.title);
      let disclosure;
      if (canOpen(group)) {
        disclosure = element("button", { type: "button", className: "pg-tw" },
          element("span", { textContent: "▶\uFE0E", ariaHidden: "true" }));
        disclosure.dataset.groupOpen = group.id;
        disclosure.setAttribute("aria-expanded", "false");
        disclosure.setAttribute("aria-label", tr("Show {group}", { group: group.title }));
      } else {
        disclosure = element("span", { className: "pg-tw", ariaHidden: "true" });
      }
      row.prepend(disclosure);
      row.classList.toggle("pg-off", group.dimmed !== null);
      return (blocks[group.id] = element("div", {}, row));
    }));
  }

  // An open group's settings, then "Everything else, at its default".
  function subRows(group) {
    const rows = group.rows.map((r, i) => {
      // The film group's two go by name; the others by what the file does.
      const entry = group.id === "film" ? ["film", "paper"][i] : r.entry;
      const row = tickRow("pg-sub", { entry, index: i }, r.title);
      setValue(row, r.value);
      return row;
    });
    if (hasRest(group.id)) rows.push(tickRow("pg-sub", { rest: group.id }, tr("Everything else, at its default")));
    return rows;
  }

  function setOpen(id, open) {
    const block = blocks[id], disclosure = block.querySelector("button[data-group-open]");
    if (!disclosure || (disclosure.getAttribute("aria-expanded") === "true") === open) return;
    disclosure.setAttribute("aria-expanded", String(open));
    if (!open) {
      // Focus on a setting that is going stays with its group.
      if (document.activeElement !== disclosure && [...block.children].slice(1).some((row) => row.contains(document.activeElement))) disclosure.focus();
      while (block.children.length > 1) block.lastChild.remove();
      return;
    }
    block.append(...subRows(choice.groups.find((g) => g.id === id)));
    paintList();
    // Bring its rows into the list, keeping its own row in sight.
    const box = list.getBoundingClientRect(), under = block.getBoundingClientRect().bottom - box.bottom + 4;
    if (under > 0) list.scrollTop += Math.min(under, block.getBoundingClientRect().top - box.top - 4);
  }

  // The ticks as the choice has them, in place: focus and scroll stay.
  function paintList() {
    for (const group of choice.groups) {
      const block = blocks[group.id], [head, ...rows] = block.children;
      const box = head.querySelector("input"), tick = groupTick(group);
      box.checked = tick === "on";
      box.indeterminate = tick === "mixed";
      box.disabled = group.dimmed !== null;
      setValue(head, groupValue(group));
      rows.forEach((row) => {
        const input = row.querySelector("input");
        input.checked = input.dataset.rest ? group.rest : group.rows[input.dataset.index].ticked;
      });
    }
  }

  // The name's problem, the messages and the buttons.
  function render() {
    const problem = nameProblem(nameField.value), some = canSave(choice);
    const message = problem ?? exportError;
    $("preset-name-problem").textContent = $("preset-name-problem").title = message;
    $("preset-name-problem").hidden = !message;
    $("preset-empty").hidden = !!message || some;
    nameField.setAttribute("aria-invalid", String(!!problem));
    const preparing = !exportError && (!exportText || !linkField.value) && !linkStatus.textContent;
    linkField.placeholder = !some ? "" : problem ? tr("Enter a valid name for a link.") : preparing ? tr("Preparing link…") : "";
    $("download-preset").disabled = !exportText || !!problem || stale;
    $("copy-link").disabled = !linkField.value;
  }

  // The file, again after `wait`: the ticks changed (or the dialog opened).
  function renew(wait) {
    clearTimeout(exportTimer);
    clearTimeout(linkTimer);
    const made = ++exports;
    links++;
    exportText = null;
    exportError = "";
    stale = true;
    linkField.value = "";
    linkStatus.textContent = "";
    paintList();
    render();
    if (!canSave(choice)) return;
    const args = exportArguments(choice);
    exportTimer = setTimeout(async () => {
      try {
        const text = await app.call("exportPreset", ...args);
        if (made !== exports) return;
        exportText = text;
        makeLink();
      } catch (e) {
        if (made !== exports) return;
        exportError = tr("Couldn’t export the preset: {message}", { message: e.message });
        render();
      }
    }, wait);
  }

  function makeLink() {
    clearTimeout(linkTimer);
    const made = ++links;
    linkField.value = "";
    linkStatus.textContent = "";
    render();
    if (!exportText || nameProblem(nameField.value)) return;
    const name = nameField.value, text = exportText;
    linkTimer = setTimeout(async () => {
      try {
        const value = await encodeLink(name, text);
        if (made !== links || !exportDialog.open) return;
        linkField.value = linkUrl(location, value);
      } catch (e) {
        if (made !== links) return;
        // The file can still be downloaded.
        linkStatus.textContent = e instanceof LinkError ? e.message : tr("Couldn’t make a link: {message}", { message: e.message });
      }
      stale = false;
      render();
    }, 120);
  }

  const groupIn = (target) => Object.keys(blocks).find((id) => blocks[id].contains(target));
  list.addEventListener("change", (ev) => {
    const box = ev.target, id = groupIn(box);
    if (!choice || !id) return;
    if (box.dataset.groupTick) toggleGroup(choice, id);
    else if (box.dataset.rest) toggleRest(choice, id);
    else toggleRow(choice, id, Number(box.dataset.index));
    renew(150);
  });
  list.addEventListener("click", (ev) => {
    const disclosure = ev.target.closest("button[data-group-open]");
    if (disclosure) {
      setOpen(disclosure.dataset.groupOpen, disclosure.getAttribute("aria-expanded") !== "true");
      return;
    }
    // With a pointer, a value isn't part of the tick: a group's opens it.
    const value = ev.target.closest(".pg-val");
    if (!value || finger()) return;
    ev.preventDefault();
    if (value.closest(".pg-group")) {
      const id = groupIn(value), open = blocks[id].querySelector("button[data-group-open]");
      if (open) setOpen(id, open.getAttribute("aria-expanded") !== "true");
    }
  });
  $("preset-all").addEventListener("click", () => { setAll(choice, true); renew(150); });
  $("preset-none").addEventListener("click", () => { setAll(choice, false); renew(150); });
  // The dialog's keys are its own, not the editor's.
  exportDialog.addEventListener("keydown", (ev) => {
    ev.stopPropagation();
    // Return downloads from the name field only; from a tick or the link it
    // would submit the form, which closes the dialog.
    if (ev.key === "Enter" && ev.target.matches("input")) {
      ev.preventDefault();
      if (ev.target === nameField) $("download-preset").click();
      return;
    }
    const row = ev.target.closest(".pg-group");
    if (row && (ev.key === "ArrowRight" || ev.key === "ArrowLeft")) {
      ev.preventDefault();
      setOpen(groupIn(row), ev.key === "ArrowRight");
    }
  });
  nameField.addEventListener("input", makeLink);
  // The groups ticked now are where the next preset starts.
  const keepGroups = (groups) => app.remember("presetGroups", groups);
  $("download-preset").addEventListener("click", () => {
    if (!exportText || stale || nameProblem(nameField.value)) return;
    keepGroups(rememberedGroups(choice));
    save(nameField.value, exportText);
  });
  $("copy-link").addEventListener("click", async () => {
    const url = linkField.value, made = links, groups = rememberedGroups(choice);
    if (!url) return;
    let copied = true;
    try {
      await navigator.clipboard.writeText(url);
    } catch {
      // Without clipboard access, select it to copy by hand.
      linkField.focus();
      linkField.select();
      copied = !!document.execCommand?.("copy");
    }
    if (copied) keepGroups(groups);
    // A tick or a new name since: the message would be about another link.
    if (made === links) linkStatus.textContent = copied ? tr("Link copied.") : tr("Select the link and copy it.");
  });
  linkField.addEventListener("focus", () => linkField.select());
  exportDialog.addEventListener("close", () => {
    // The event comes late: not after the dialog has been opened again.
    if (exportDialog.open) return;
    exports++;
    links++;
    clearTimeout(exportTimer);
    clearTimeout(linkTimer);
    choice = exportText = null;
    list.replaceChildren();
    blocks = {};
    more.focus();
  });

  // ---- Incoming link ----------------------------------------------------------------------

  // A link's preset shows over the editor; nothing opens, downloads or
  // renders until Try. Each link (or closing) makes an earlier one's
  // pending work stale.
  let incoming = null, arrivals = 0, returnFocus = null;

  async function arrive() {
    const value = linkValue(location.hash);
    if (value === null) return;
    // Read once: reloading or sharing the address afterwards doesn't bring
    // it back, and a later link to the same preset is a new arrival.
    history.replaceState(history.state, "", location.pathname + location.search);
    const arrival = ++arrivals;
    incoming = null;
    showIncoming({ loading: true });
    try {
      const { name, text } = await decodeLink(value);
      if (arrival !== arrivals) return;
      // The shared importer validates it (against the edit as it is; the
      // edit doesn't change).
      await app.engineReady();
      const { params, film: current, paper: on } = app.state();
      const r = await app.call("importPreset", text, JSON.stringify(params), current, on);
      if (arrival !== arrivals) return;
      incoming = { name, text, arrival };
      showIncoming({ name, stocks: whatItBrings(r) });
    } catch (e) {
      if (arrival !== arrivals) return;
      showIncoming({ problem: e instanceof LinkError ? e.message : tr("This preset can’t be used: {message}", { message: e.message }) });
    }
  }
  // The stocks, or for a preset without one of them what it holds and what
  // the photograph keeps, as desktop's tiles say it.
  function whatItBrings(r) {
    const film = app.stockName(r.film) ?? r.film, paper = app.stockName(r.paper) ?? r.paper;
    const includes = r.includes ? JSON.parse(r.includes) : null;
    if (includes && !includes.film) {
      const holds = holdsSummary({ catalog: app.catalog(), includes, takes: r.takes });
      return [holds, tr("keeps the photo’s film")].filter(Boolean).join("\n");
    }
    if (includes && !includes.paper) return `${film}\n${tr("keeps the photo’s paper")}`;
    const params = JSON.parse(r.params);
    if (labScanning(params)) return `${film} · ${scannerName(scannerId(params))}`;
    return params.io.scan_film ? tr("{film} · scanned directly", { film }) : `${film} · ${paper}`;
  }
  function showIncoming({ loading = false, name = "", stocks = "", problem = null }) {
    $("incoming-preset").hidden = !!problem;
    $("incoming-problem").hidden = !problem;
    $("incoming-reason").textContent = problem ?? "";
    $("incoming-name").textContent = loading ? tr("Reading the preset…") : name;
    $("incoming-stocks").textContent = stocks;
    $("incoming-try").disabled = loading;
    $("incoming-download").disabled = loading;
    if (!incomingDialog.open) {
      if (exportDialog.open) exportDialog.close();
      returnFocus = document.activeElement;
      incomingDialog.showModal();
    }
    (problem ? incomingDialog.querySelector("#incoming-problem .btn") : $("incoming-try")).focus();
  }
  $("incoming-try").addEventListener("click", async () => {
    const preset = incoming;
    if (!preset || preset.arrival !== arrivals) return;
    incoming = null;
    incomingDialog.close();
    // Waits for an apply already running, rather than dropping the user's
    // Try; a link arriving meanwhile supersedes it.
    const tried = arrivals;
    while (applying) await applying;
    if (tried !== arrivals) return;
    await apply(preset.text, preset.name, { sample: true });
  });
  $("incoming-download").addEventListener("click", () => {
    if (incoming) save(incoming.name, incoming.text);
  });
  incomingDialog.addEventListener("close", () => {
    arrivals++;
    (returnFocus?.isConnected ? returnFocus : more).focus?.();
  });
  addEventListener("hashchange", () => void arrive());

  return {
    sync,
    arrive,
    // For checks (web/checks/presets.mjs).
    apply,
    busy: () => !!applying,
  };
}
