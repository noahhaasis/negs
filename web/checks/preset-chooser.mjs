// Choosing what a preset saves, in a real page (docs/web-presets-design.md):
// the export dialog's groups and ticks, that nothing moves, that Download and
// Copy link are only ever for the ticks shown, the remembered groups, and the
// keyboard. Applying such a preset: preset-chooser-apply.mjs.
//   node web/serve.mjs 8137 &
//   node web/cdp.mjs http://localhost:8137/ web/checks/preset-chooser.mjs 3000
//   VIEW=390x844@3m node web/cdp.mjs http://localhost:8137/ web/checks/preset-chooser.mjs 3000   (phone)
import { dialogHelpers, helpers, input } from "./preset-page.mjs";

export default async ({ evaluate, send }) => {
  const log = [], failures = [];
  const check = (name, ok, detail) => { log.push({ name, ok: !!ok, ...(detail === undefined ? {} : { detail }) }); if (!ok) failures.push(name); };
  const ev = (body) => evaluate(body);
  const { press, click } = input(send);
  // A change in every group, and a border: no photograph needed.
  const setUp = () => ev(`
    await engineReady(); await until(() => !$("more").disabled);
    negs.start("kodak_portra_400", "kodak_portra_endura", {
      "camera.lens_blur_um": 4, "enlarger.print_exposure": 1.2, "film_render.grain.amount": 1.3, "scanner.lens_blur": 0.5,
      "io.raw_white_balance.mode": "daylight", "camera.auto_exposure_method": "matrix", "prep.highlights": -20, "prep.saturation": 12,
      "vignette.amount": -30, "vignette.feather": 70,
    });
    negs.border({ enabled: true, style: "keyline", width: 0.05 });
    await wait(50);`);
  const ticks = () => ev(`return Object.fromEntries(GROUPS.map((id) => [id, groupBox(id).indeterminate ? "mixed" : groupBox(id).checked]));`);
  const at = (selector) => ev(`
    const el = document.querySelector(${JSON.stringify(selector)}); el.scrollIntoView({ block: "nearest" });
    const r = el.getBoundingClientRect(), x = r.x + r.width / 2, y = r.y + r.height / 2;
    return { x, y, hit: el.contains(document.elementFromPoint(x, y)) };`);
  await ev(helpers + dialogHelpers);
  await setUp();

  // ---- As it opens ------------------------------------------------------------

  const opened = await ev(`
    const open = await openExport(); const ready = !!(await prepared());
    return { open, ready, groups: [...document.querySelectorAll("input[data-group-tick]")].map((i) => i.dataset.groupTick),
      expanded: [...document.querySelectorAll("button[data-group-open]")].map((b) => [b.dataset.groupOpen, b.getAttribute("aria-expanded")]),
      rows: document.querySelectorAll("#preset-groups input[data-entry], #preset-groups input[data-rest]").length,
      empty: !$("preset-empty").hidden, stored: localStorage.getItem("negs.presetGroups") };`);
  check("the dialog opens with its file and link ready", opened.open && opened.ready, opened);
  check("seven groups in order", opened.groups.join() === "film,lab,scan,white_balance,prep,vignette,border", opened.groups);
  check("groups start closed", opened.rows === 0 && opened.expanded.length === 6 && opened.expanded.every(([, e]) => e === "false"), opened);
  const first = await ticks();
  check("before the first preset everything but Prep and Border is ticked", opened.stored === null && !opened.empty
    && JSON.stringify(first) === JSON.stringify({ film: true, lab: true, scan: true, white_balance: true, prep: false, vignette: true, border: false }), first);

  // ---- Nothing moves ----------------------------------------------------------

  // Every frame from here: where the dialog and its fixed parts are.
  await ev(`
    globalThis.FIXED = ["#export-dialog", "#download-preset", "#copy-link", "#export-dialog footer button[value=close]", "#export-dialog .dismiss",
      "#preset-name", "#preset-link", "#preset-groups", "#preset-all", "#preset-none"];
    globalThis.places = () => FIXED.map((s) => { const r = document.querySelector(s).getBoundingClientRect(); return [s, r.x, r.y, r.width, r.height].join(" "); });
    // Once the sheet or dialog has arrived.
    await wait(400);
    globalThis.start = places(); globalThis.moved = []; globalThis.watching = true;
    const look = () => { if (!watching) return; const now = places(); now.forEach((p, i) => { if (p !== start[i] && !moved.includes(p)) moved.push(p); }); requestAnimationFrame(look); };
    look();`);
  const still = async (name) => {
    const r = await ev(`await wait(120); const now = places(); return { moved: moved.splice(0), now: now.filter((p, i) => p !== start[i]) };`);
    check(`nothing moves: ${name}`, !r.moved.length && !r.now.length, r.moved.length || r.now.length ? { ...r, start: await ev(`return start;`) } : undefined);
  };
  await ev(`groupBox("prep").click(); await prepared();`);
  await still("a group ticked");
  await ev(`openGroup("lab");`);
  await still("a group opened");
  await ev(`entryBox("camera.lens_blur_um").click(); await prepared();`);
  await still("a setting unticked");
  const lab = await ev(`return { mixed: groupBox("lab").indeterminate, rest: restBox("lab").checked,
    rows: [...document.querySelectorAll("#preset-groups input[data-entry]")].map((i) => i.dataset.entry) };`);
  check("an open group lists its changed settings, then Everything else, ticked; unticking one gives a dash",
    lab.mixed && lab.rest && lab.rows.join() === "camera.lens_blur_um,film_render.grain.amount,enlarger.print_exposure", lab);
  const dash = await ev(`groupBox("lab").click(); const on = [groupBox("lab").checked, groupBox("lab").indeterminate, entryBox("camera.lens_blur_um").checked];
    groupBox("lab").click(); const off = [groupBox("lab").checked, entryBox("camera.lens_blur_um").checked, restBox("lab").checked];
    groupBox("lab").click(); await prepared(); return { on, off };`);
  check("a group's tick: all on from a dash, then all off", JSON.stringify(dash) === JSON.stringify({ on: [true, false, true], off: [false, false, false] }), dash);
  const all = await ev(`
    for (const b of document.querySelectorAll("button[data-group-open]")) openGroup(b.dataset.groupOpen);
    await wait(50);
    const list = $("preset-groups");
    return { rest: [...document.querySelectorAll("input[data-rest]")].map((i) => i.dataset.rest), film: ["film", "paper"].map((e) => !!entryBox(e)),
      scrolls: list.scrollHeight > list.clientHeight,
      wide: [list.scrollWidth - list.clientWidth, $("export-dialog").scrollWidth - $("export-dialog").clientWidth, document.documentElement.scrollWidth - innerWidth] };`);
  check("Everything else in every group but Film and paper and Border", all.rest.join() === "lab,scan,white_balance,prep,vignette" && all.film.join() === "true,true", all);
  check("all open: the list scrolls, nothing scrolls sideways", all.scrolls && all.wide.every((w) => w <= 0), all);
  await still("every group open");
  await ev(`$("preset-groups").scrollTop = 1e6;`);
  await still("the list scrolled to its end");
  await ev(`for (const b of document.querySelectorAll("button[data-group-open]")) b.click();`);
  await still("every group closed");
  // A tap or click anywhere down a row's words ticks it: the label is as tall
  // as its row.
  await ev(`for (const b of document.querySelectorAll("button[data-group-open]")) openGroup(b.dataset.groupOpen); $("preset-groups").scrollTop = 0; await wait(100);`);
  const short = await ev(`return [...document.querySelectorAll(".pg-row")].map((row) => ({
      title: row.querySelector(".pg-title").textContent, row: Math.round(row.getBoundingClientRect().height), tick: Math.round(row.querySelector("label").getBoundingClientRect().height) }))
    .filter((r) => r.row - r.tick > 1);`);
  check("every row's tick is as tall as its row", !short.length, { rows: short.length, first: short.slice(0, 3) });
  const low = await ev(`
    const row = entryBox("film_render.grain.amount").closest(".pg-row"); row.scrollIntoView({ block: "center" }); await wait(50);
    const r = row.getBoundingClientRect(), t = row.querySelector(".pg-title").getBoundingClientRect();
    return { x: t.x + 10, y: r.y + r.height / 2 + 3, before: entryBox("film_render.grain.amount").checked };`);
  await click(low);
  const tapped = await ev(`const now = entryBox("film_render.grain.amount").checked; if (now !== ${low.before}) entryBox("film_render.grain.amount").click(); await prepared(); return now;`);
  check("a click just below a setting row's middle ticks it", tapped !== low.before, { low, tapped });
  await ev(`for (const b of document.querySelectorAll("button[data-group-open][aria-expanded=true]")) b.click(); $("preset-groups").scrollTop = 0;`);
  const badName = await ev(`
    const set = (v) => { $("preset-name").value = v; $("preset-name").dispatchEvent(new Event("input")); };
    set("bad/name"); await wait(200);
    const bad = { download: $("download-preset").disabled, copy: $("copy-link").disabled, link: $("preset-link").value, problem: !$("preset-name-problem").hidden && $("preset-name-problem").textContent };
    set("x".repeat(200)); await wait(200);
    const long = !$("preset-name-problem").hidden && $("preset-name-problem").textContent;
    return { bad, long };`);
  check("a bad name says why and disables both", badName.bad.download && badName.bad.copy && !badName.bad.link && /can’t contain/.test(badName.bad.problem) && /at most/.test(badName.long), badName);
  await still("a bad name");
  await ev(`$("preset-name").value = "Mine"; $("preset-name").dispatchEvent(new Event("input")); await prepared();`);
  const none = await ev(`
    $("preset-none").click(); await wait(500);
    return { empty: !$("preset-empty").hidden && $("preset-empty").textContent, download: $("download-preset").disabled, copy: $("copy-link").disabled,
      link: $("preset-link").value, ticked: GROUPS.filter((id) => groupBox(id).checked || groupBox(id).indeterminate) };`);
  check("nothing ticked: says so, no link, both disabled", none.empty === "Tick at least one." && none.download && none.copy && !none.link && !none.ticked.length, none);
  await still("an empty selection");
  await ev(`$("preset-name").value = "bad/name"; $("preset-name").dispatchEvent(new Event("input")); await wait(100);`);
  await still("an empty selection with a bad name");
  await ev(`$("preset-name").value = "Mine"; $("preset-name").dispatchEvent(new Event("input")); $("preset-all").click(); await prepared();`);
  await still("All again");
  await ev(`watching = false;`);
  const inside = [];
  for (const selector of ["#download-preset", "#copy-link", "#export-dialog footer button[value=close]", "#export-dialog .dismiss", "#preset-all", "#preset-none"]) {
    inside.push([selector, await at(selector)]);
  }
  check("every button is on screen and nothing covers it", inside.every(([, p]) => p.hit), inside);

  // ---- The buttons are for the ticks shown ------------------------------------

  const quick = await ev(`
    downloads.length = 0;
    openGroup("lab"); openGroup("prep");
    entryBox("camera.lens_blur_um").click(); entryBox("enlarger.print_exposure").click(); restBox("lab").click();
    groupBox("scan").click(); entryBox("prep.saturation").click(); entryBox("camera.lens_blur_um").click();
    const at = { download: $("download-preset").disabled, copy: $("copy-link").disabled, link: $("preset-link").value };
    $("download-preset").click(); $("copy-link").click();
    const early = downloads.length;
    await prepared();
    const file = await downloadPreset();
    const { decodeLink } = await import("./presets.js");
    const link = await decodeLink(new URL($("preset-link").value).hash.slice("#preset=".length));
    return { at, early, name: file.name, includes: JSON.parse(file.text).negs_includes, same: link.text === file.text, linkName: link.name };`);
  check("right after ticks both are disabled and neither saves", quick.at.download && quick.at.copy && !quick.at.link && quick.early === 0, quick);
  const lab2 = quick.includes?.lab, sorted = (l) => [...(l ?? [])].sort().join();
  check("the file is for the last tick", quick.name === "Mine.json" && sorted(lab2?.only) === "camera.lens_blur_um,film_render.grain.amount"
    && !quick.includes.scan && sorted(quick.includes.prep?.except) === "prep.saturation" && quick.includes.border?.style === "keyline"
    && quick.includes.film === true && quick.includes.paper === true, quick.includes);
  check("the link carries the same file and name", quick.same && quick.linkName === "Mine", quick.linkName);
  // Ticks and Download presses interleaved for a while: whatever does save
  // must say what the tick said at that press.
  const race = await ev(`
    downloads.length = 0;
    const box = () => entryBox("camera.lens_blur_um"), saved = [];
    for (let i = 0; i < 12; i++) {
      box().click();
      for (const end = Date.now() + (i % 4) * 130; ;) {
        const count = downloads.length, ticked = box().checked;
        $("download-preset").click();
        if (downloads.length > count) saved.push({ ticked, file: downloads.at(-1) });
        if (Date.now() >= end) break;
        await wait(15);
      }
    }
    await prepared(); const ticked = box().checked; $("download-preset").click(); saved.push({ ticked, file: downloads.at(-1) });
    const wrong = [];
    for (const s of saved) {
      const only = JSON.parse((await s.file).text).negs_includes.lab.only;
      if (only.includes("camera.lens_blur_um") !== s.ticked) wrong.push({ ticked: s.ticked, only });
    }
    return { saved: saved.length, wrong: wrong.length, first: wrong[0] };`);
  check("no download between ticks is out of date", race.saved > 1 && race.wrong === 0, race);
  const renamed = await ev(`
    const set = (v) => { $("preset-name").value = v; $("preset-name").dispatchEvent(new Event("input")); };
    const old = $("preset-link").value;
    set("Renamed"); const at = { copy: $("copy-link").disabled, link: $("preset-link").value };
    const file = await downloadPreset();
    await prepared();
    const { decodeLink } = await import("./presets.js");
    return { at, file: file?.name, link: (await decodeLink(new URL($("preset-link").value).hash.slice("#preset=".length))).name };`);
  check("a new name: the old link is gone at once, the file already has the name", renamed.at.copy && !renamed.at.link && renamed.file === "Renamed.json" && renamed.link === "Renamed", renamed);
  await ev(`await closeExport();`);

  // ---- Remembered groups -------------------------------------------------------

  const reload = async () => {
    await send("Page.reload");
    await new Promise((r) => setTimeout(r, 1500));
    await ev(helpers + dialogHelpers);
    await setUp();
    await ev(`await openExport(); await wait(50);`);
  };
  // The race above ended with Scan off and Prep on, and downloaded.
  const kept = { film: true, lab: true, scan: false, white_balance: true, prep: true, vignette: true, border: true };
  await reload();
  const back = await ticks();
  check("after a reload the groups are as last downloaded, a partly ticked one on", JSON.stringify(back) === JSON.stringify(kept), back);
  const singles = await ev(`openGroup("lab"); openGroup("prep");
    return [entryBox("camera.lens_blur_um").checked, entryBox("enlarger.print_exposure").checked, restBox("lab").checked, entryBox("prep.saturation").checked];`);
  check("single settings start ticked again", singles.every(Boolean), singles);
  for (const [how, close] of [["Close", `await closeExport();`], ["the corner button", `$("export-dialog").querySelector(".dismiss").click(); await wait(30);`], ["Escape", null]]) {
    await ev(`groupBox("film").click(); groupBox("scan").click(); await prepared();`);
    if (close) await ev(close);
    else { await press("Escape"); await ev(`await wait(50);`); }
    const r = await ev(`const closed = !$("export-dialog").open, focus = document.activeElement.id; const stored = localStorage.getItem("negs.presetGroups");
      await openExport(); await wait(50); return { closed, focus, stored };`);
    const now = await ticks();
    check(`${how} closes, focuses ⋯ and remembers nothing`, r.closed && r.focus === "more" && JSON.stringify(now) === JSON.stringify(kept), { ...r, now });
  }
  await ev(`groupBox("film").click(); await prepared();`);
  const copy = await at("#copy-link");
  await click(copy);
  const copied = await ev(`await until(() => /copied|Select the link/.test($("preset-link-status").textContent), 5000);
    return { status: $("preset-link-status").textContent, open: $("export-dialog").open, stored: JSON.parse(localStorage.getItem("negs.presetGroups")) };`);
  check("Copy link remembers the groups and keeps the dialog open", copied.open && !copied.stored.includes("film") && copied.stored.includes("lab"), copied);
  await ev(`await closeExport();`);
  await reload();
  const afterCopy = await ticks();
  check("after a reload they are as last copied", afterCopy.film === false && afterCopy.lab === true && afterCopy.scan === false, afterCopy);

  // Nothing to save in Prep and Border: dimmed, and what was remembered waits.
  const dimmed = await ev(`
    await closeExport(); negs.reset(); negs.border({ enabled: false }); await wait(100); await openExport(); await prepared();
    const line = (id) => groupBox(id).closest(".pg-row").textContent;
    const out = { prep: [groupBox("prep").disabled, groupBox("prep").checked, line("prep")], border: [groupBox("border").disabled, groupBox("border").checked, line("border")],
      openers: [...document.querySelectorAll("button[data-group-open]")].map((b) => b.dataset.groupOpen), lab: line("lab") };
    await downloadPreset();
    out.stored = JSON.parse(localStorage.getItem("negs.presetGroups")); out.includes = JSON.parse((await downloads.at(-1)).text).negs_includes;
    await closeExport(); return out;`);
  check("Prep and Border with nothing to save are dimmed and say why", dimmed.prep[0] && !dimmed.prep[1] && /nothing set/.test(dimmed.prep[2])
    && dimmed.border[0] && !dimmed.border[1] && /no border/.test(dimmed.border[2]), dimmed);
  check("groups without changes don't open and read at default", dimmed.openers.join() === "film" && /at default/.test(dimmed.lab), dimmed);
  check("a dimmed group stays remembered and isn't saved", dimmed.stored.includes("prep") && dimmed.stored.includes("border") && !dimmed.includes.prep && !dimmed.includes.border, dimmed);

  // ---- Keys -------------------------------------------------------------------

  await setUp();
  await ev(`localStorage.removeItem("negs.presetGroups"); downloads.length = 0; await openExport(); await prepared(); openGroup("lab");`);
  const where = () => ev(`return { open: $("export-dialog").open, downloads: downloads.length, rotate: negs.state().params.io.rotate_cw ?? 0,
    crop: !!negs.cropSession(), original: negs.showingOriginal(), focus: document.activeElement.id || document.activeElement.dataset.entry || document.activeElement.dataset.groupTick || document.activeElement.dataset.groupOpen || document.activeElement.tagName };`);
  const before = await where();
  const focus = (expression) => ev(`${expression}.focus(); await prepared();`);
  for (const [name, expression] of [["a group's tick", `groupBox("lab")`], ["a setting's tick", `entryBox("camera.lens_blur_um")`],
    ["Everything else", `restBox("lab")`], ["the link", `$("preset-link")`]]) {
    await focus(expression);
    await press("Enter"); await ev(`await wait(80);`);
    const r = await where();
    check(`Return on ${name} neither downloads nor closes`, r.open && r.downloads === 0, r);
  }
  await focus(`opener("scan")`);
  await press("Enter"); await ev(`await wait(80);`);
  const disclosed = await ev(`return opener("scan").getAttribute("aria-expanded");`);
  check("Return on a disclosure opens it and nothing else", disclosed === "true" && (await where()).downloads === 0, disclosed);
  await focus(`groupBox("vignette")`);
  await press("ArrowRight");
  const right = await ev(`return opener("vignette").getAttribute("aria-expanded");`);
  await press("ArrowLeft");
  const left = await ev(`return opener("vignette").getAttribute("aria-expanded");`);
  check("Right and Left open and close the focused group", right === "true" && left === "false", { right, left });
  await press(" "); await ev(`await wait(50);`);
  const spaced = await ev(`return groupBox("vignette").checked;`);
  await press(" "); await ev(`await prepared();`);
  check("Space ticks and unticks", spaced === false && (await ev(`return groupBox("vignette").checked;`)) === true, spaced);
  for (const expression of [`groupBox("lab")`, `opener("lab")`, `$("copy-link")`, `$("download-preset")`, `$("preset-all")`]) {
    await focus(expression);
    await press("r"); await press("c"); await press("\\"); await press("k", 4);
  }
  const after = await where();
  check("editor shortcuts don't fire from the dialog", after.open && after.rotate === before.rotate && !after.crop && !after.original && after.downloads === 0, { before, after });
  await focus(`$("preset-name")`);
  await press("Enter"); await ev(`await wait(80);`);
  const named = await where();
  check("Return in the name field downloads and keeps the dialog", named.open && named.downloads === 1, named);
  await focus(`$("download-preset")`);
  await press("Enter"); await ev(`await wait(80);`);
  check("Return on Download downloads once", (await where()).downloads === 2, await where());

  return { passed: log.filter((l) => l.ok).length, failed: failures.length, failures, log };
};
