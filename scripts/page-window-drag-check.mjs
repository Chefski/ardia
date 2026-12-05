#!/usr/bin/env node
import { chmodSync, mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { GpuiControl, gpuiSeedSession, writeGpuiAccess } from "./benchmarks/desktop/gpui-driver.mjs";
import { devtools, launch, sleep } from "./lib/instance.mjs";

const usage = `Checks which presses at the top of a page the window drag would take, as the page's renderer decides it (#1145, #6830).

  node scripts/page-window-drag-check.mjs <Ardia.app> [--port CDP] [--page-port HTTP]

It opens a hidden instance with ARDIA_TEST_INPUT=1 on local pages built like real sites: YouTube's app root and
role=banner masthead with delegated click and mouse listeners on the root, body, document and window, GitHub's
header rendered into a short full-width React root, SvelteKit's display:contents mount, and controls a press must
keep (a button, a link, text, a role=slider, a full-width scrubber with its own pointerdown, a touch-action:none
track, a narrow wrapper with a mousedown listener, a display:contents wrapper with one, a page top whose html or
body has its own listener). For each case it asks test.pageWindowDrag, which runs the same page script and Blink
listener check a real press runs, at page zooms from 75 % to 150 %. It fails unless each zoom took effect and one
of them made the page's clientWidth round above its true width. The window, band and layout checks around it need
a real mouse in an active window and aren't covered. Prints one JSON line per case.
Exits 0 when every case answers as expected, 1 when any doesn't, and 2 on a usage error. macOS only.`;

const parsed = (() => {
  try {
    return parseArgs({
      allowPositionals: true,
      options: {
        port: { type: "string", default: "9771" },
        "page-port": { type: "string", default: "9772" },
        help: { type: "boolean", short: "h", default: false },
      },
    });
  } catch {
    return null;
  }
})();
const opt = parsed?.values ?? {};
const positionals = parsed?.positionals ?? [];
const whole = (text) => /^\d+$/.test(text ?? "") && Number(text) >= 1024 && Number(text) <= 65535 ? Number(text) : null;
const cdpPort = whole(opt.port);
const pagePort = whole(opt["page-port"]);
if (opt.help) {
  console.log(usage);
  process.exit(0);
}
if (!parsed || positionals.length !== 1 || cdpPort === null || pagePort === null || cdpPort === pagePort) {
  console.log(usage);
  process.exit(2);
}
if (process.platform !== "darwin") {
  console.error("page-window-drag-check: macOS only");
  process.exit(2);
}

const app = positionals[0];
const delegate = (target) => `for (const type of ["click", "mousedown", "mouseup", "mousemove", "pointerdown", "pointermove", "pointerup"]) ${target}.addEventListener(type, () => {});`;
const page = (title, style, body, script) => `<!doctype html><meta charset=utf-8><title>${title}</title>
<style>body{margin:0;font:14px system-ui}${style}</style>${body}<main style="height:2000px"></main>
<script>${delegate("window")}${delegate("document")}${delegate("document.body")}${script}</script>`;
const PAGES = {
  youtube: page("youtube",
    "yt-app{display:block}yt-masthead{display:block;height:56px}#container{display:flex;align-items:center;height:56px;padding:0 16px}#logo{width:90px;height:20px;background:red}",
    `<yt-app id=app><yt-masthead role=banner><div id=container><a id=logo href="#home"></a><div id=blank style="flex:1;align-self:stretch"></div><button id=signin>Sign in</button></div></yt-masthead><div style="height:1200px"></div></yt-app>`,
    `${delegate("document.getElementById('app')")}document.querySelector("yt-masthead").addEventListener("click", () => {});`),
  github: page("github",
    "#partial{display:block}header{display:flex;align-items:center;gap:16px;height:54px;padding:0 16px;background:#eee}#gap{flex:1;align-self:stretch}",
    `<div id=partial><header role=banner><a id=home href="#home">Home</a><div id=gap></div><input id=search placeholder=Search></header></div>`,
    delegate("document.getElementById('partial')")),
  controls: page("controls",
    "header{display:flex;align-items:center;gap:20px;height:54px;padding:0 16px}#track{width:120px;height:24px;background:#8c8;touch-action:none}#slider{width:120px;height:24px;background:#88f}#narrow{width:120px;height:30px;display:flex}#narrow>div,#contents>div{flex:1;background:#fc8}#contents{display:contents}#contents>div{width:120px;height:30px}",
    `<div id=root><header><button id=btn>Button</button><a id=link href="#x">Link</a><div id=text>Header text</div><div id=slider role=slider></div><div id=track></div><div id=narrow><div id=narrowchild></div></div><div id=contents><div id=contentschild></div></div><div id=open style="flex:1;align-self:stretch"></div></header></div>`,
    `${delegate("document.getElementById('root')")}document.getElementById("narrow").addEventListener("mousedown", () => {});document.getElementById("contents").addEventListener("mousedown", () => {});`),
  sveltekit: page("sveltekit",
    "header{display:flex;align-items:center;gap:16px;height:54px;padding:0 16px;background:#fde}#svgap{flex:1;align-self:stretch}",
    `<div id=mount style="display: contents"><header><a id=svhome href="#home">Home</a><div id=svgap></div></header></div>`,
    delegate("document.getElementById('mount')")),
  rootlisteners: page("rootlisteners",
    "body{margin-top:80px}",
    "",
    `document.documentElement.addEventListener("pointerdown", () => {});`),
  bodytop: page("bodytop",
    "body{padding-top:80px}",
    "",
    ""),
  bodyclick: `<!doctype html><meta charset=utf-8><title>bodyclick</title><style>body{margin:0;padding-top:80px}</style><main style="height:2000px"></main>
<script>${delegate("window")}${delegate("document")}for (const type of ["click", "mouseup", "pointerup"]) document.body.addEventListener(type, () => {});</script>`,
  touchroot: `<!doctype html><meta charset=utf-8><title>touchroot</title><style>html,body{touch-action:none}body{margin:0;padding-top:80px}</style><main style="height:2000px"></main>
<script>${delegate("window")}${delegate("document")}</script>`,
  roottop: page("roottop",
    "body{margin-top:80px}",
    "",
    ""),
  scrubber: page("scrubber",
    "#scrubber{height:40px;background:#fcc;user-select:none}",
    `<div id=scrubber></div>`,
    `document.getElementById("scrubber").addEventListener("pointerdown", () => {});`),
};
const CASES = [
  ["youtube", "#blank", true, "blank masthead under a landmark and a delegating app root"],
  ["youtube", "#logo", false, "logo link"],
  ["youtube", "#signin", false, "sign-in button"],
  ["github", "#gap", true, "blank header inside a short full-width React root"],
  ["github", "#search", false, "search field"],
  ["controls", "#open", true, "blank header beside controls, delegated root"],
  ["controls", "#btn", false, "button"],
  ["controls", "#link", false, "link"],
  ["controls", "#text", false, "visible text"],
  ["controls", "#slider", false, "role=slider"],
  ["controls", "#track", false, "touch-action:none track with delegated handlers"],
  ["controls", "#narrowchild", false, "blank child of a narrow wrapper with mousedown"],
  ["controls", "#contentschild", false, "blank child of a display:contents wrapper with mousedown"],
  ["scrubber", "#scrubber", false, "full-width scrubber with its own pointerdown"],
  ["sveltekit", "#svgap", true, "blank header under SvelteKit's display:contents mount with delegated listeners"],
  ["rootlisteners", "html", false, "blank page top whose html has its own pointerdown"],
  ["bodytop", "body", false, "blank page top on a body with its own listeners"],
  ["bodyclick", "body", true, "blank page top on a body with only click and release listeners (a boxed layout's gutter)"],
  ["touchroot", "body", false, "blank page top on a body with touch-action:none"],
  ["roottop", "html", true, "blank page top on html, listeners only on body, document and window"],
];

const serve = () => new Promise((resolve, reject) => {
  const server = createServer((req, res) => {
    let name = "";
    try {
      name = new URL(req.url, "http://127.0.0.1").pathname.slice(1);
    } catch {}
    const html = Object.hasOwn(PAGES, name) ? PAGES[name] : null;
    res.writeHead(html ? 200 : 404, { "content-type": "text/html", "cache-control": "no-store" });
    res.end(html ?? "");
  });
  server.once("error", reject);
  server.listen(pagePort, "127.0.0.1", () => {
    server.off("error", reject);
    resolve(server);
  });
});

const ZOOMS = [1, 1.1, 1.25, 0.9, 1.5, 0.75];
const run = async () => {
  const data = mkdtempSync(join(homedir(), ".pwd-"));
  chmodSync(data, 0o700);
  writeGpuiAccess(data);
  const base = `http://127.0.0.1:${pagePort}/`;
  const session = gpuiSeedSession(`${base}youtube`, { warnBeforeQuitting: false });
  let inst = null;
  let control = null;
  let view = null;
  const rows = [];
  let rounded = false;
  try {
    inst = await launch(app, {
      data, port: cdpPort, js: "none", ready: false, onboarded: true, session,
      files: { "telemetry.json": { sharing: false, installId: null, decidedAt: 1, askDoneAt: 1 } },
      env: { ARDIA_TEST_INPUT: "1" },
    });
    control = await GpuiControl.open(data, { timeoutMs: 60000 });
    let target = null;
    for (const end = Date.now() + 30000; !target && Date.now() < end; await sleep(200)) {
      target = (await inst.targets()).find((t) => t.type === "page" && t.url.startsWith(base));
    }
    if (!target) throw new Error("the seeded tab never loaded");
    const tabs = await control.call("tabs.list", {}, 15000);
    const tab = (tabs.result?.tabs ?? tabs.result ?? [])[0]?.id;
    if (!tab) throw new Error("no tab id from tabs.list");
    view = await devtools(target);
    let plainScale = null;
    for (const zoom of ZOOMS) {
      const zoomed = await control.call("sites.setZoom", { host: "127.0.0.1", zoom }, 15000);
      if (zoomed.error) throw new Error(`sites.setZoom: ${JSON.stringify(zoomed.error)}`);
      for (const name of Object.keys(PAGES)) {
        const url = `${base}${name}?zoom=${zoom}`;
        await view.send("Page.navigate", { url });
        let ready = false;
        for (const end = Date.now() + 15000; !ready && Date.now() < end; await sleep(150)) {
          ready = await view.eval(`location.href === ${JSON.stringify(url)} && document.readyState === "complete"`).catch(() => false);
        }
        if (!ready) throw new Error(`${url} did not load`);
        await sleep(300);
        const { scale, roundsUp } = await view.eval("({ scale: devicePixelRatio, roundsUp: document.documentElement.clientWidth > document.body.getBoundingClientRect().right })");
        if (zoom === 1) plainScale ??= scale;
        const zoomApplied = zoom === 1 ? scale === plainScale : Math.abs(scale / plainScale - zoom) < 0.02;
        rounded ||= roundsUp;
        for (const [where, selector, expected, label] of CASES.filter(([pageName]) => pageName === name)) {
          const point = await view.eval(`(() => { const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return { x: (r.left + r.width / 2) / innerWidth, y: (r.top + Math.min(r.height / 2, 20)) / innerHeight }; })()`);
          const reply = await control.call("test.pageWindowDrag", { tab, x: point.x, y: point.y }, 15000);
          const eligible = reply.result?.eligible;
          const row = { zoom, scale, zoomApplied, roundsUp, page: where, case: label, expected, eligible: eligible ?? null, ok: zoomApplied && eligible === expected, ...(reply.error ? { error: reply.error } : {}) };
          rows.push(row);
          console.log(JSON.stringify(row));
        }
      }
    }
    if (!rounded) {
      rows.push({ ok: false, error: `no zoom of ${ZOOMS.join(", ")} made the page's clientWidth round above its width; add one that does` });
      console.log(JSON.stringify(rows.at(-1)));
    }
  } catch (error) {
    rows.push({ ok: false, error: String(error?.message || error) });
    console.log(JSON.stringify(rows.at(-1)));
  } finally {
    view?.close();
    control?.close();
    if (inst) await inst.quit().catch(() => inst.kill());
    rmSync(data, { recursive: true, force: true });
  }
  return rows;
};

const server = await serve();
let rows = [];
try {
  rows = await run();
} finally {
  server.close();
}
const failed = rows.filter((row) => !row.ok).length;
console.log(JSON.stringify({ check: "page-window-drag", cases: rows.length, failed }));
process.exit(failed ? 1 : 0);
