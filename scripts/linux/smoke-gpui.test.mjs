import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, statSync, symlinkSync, watch, writeFileSync } from "node:fs";
import net from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { inflateSync } from "node:zlib";
import { FIELD_BOX, PAGE_COLOR, FIELD_COLOR, SMOKE_PAGE, TYPED_TEXT, VIRTUAL_POINTER_MANAGER, backtraceCommand, captureBacktrace, checkLayout, checkWaylandMappings, crashedBeforeSocket, displayLaunch, encodePng, findPage, holdVirtualPointer, libwaylandPaths, PAINT_MIN_PIXELS, paintVerdict, parseArgs, parsePpm, parseProcStat, quitOnceReady, resolveAppLayout, runSmoke, sampleScreenWithX11, startSway, statusReady, swayConfig, swayEnv, tabLoaded, waitForPaint, watchProcessFamily, xDisplayOf, COMPOSITED_START, launchCommand } from "./smoke-gpui.mjs";

const paintedScreen = () => ({ width: 1280, height: 1024, matched: PAINT_MIN_PIXELS + 1 });
const blankScreen = () => ({ width: 1280, height: 1024, matched: 0 });

function makeTempDir(t, beforeRemoving = () => {}) {
  const dir = mkdtempSync(join(tmpdir(), "smoke-gpui-test-"));
  t.after(() => {
    try {
      beforeRemoving(dir);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
  return dir;
}

function killRecorded(pidFile) {
  let pid;
  try {
    pid = Number(readFileSync(pidFile, "utf8").trim());
  } catch {
    return;
  }
  if (!Number.isInteger(pid) || pid <= 0) return;
  try {
    process.kill(pid, "SIGKILL");
  } catch {}
}

function fakeApp(quitExit = 0, { replyToQuit = true, quitting = "true", handOff = null, headlessExit = 21, headlessLine = "Another Ardia (pid 7) is using the profile in " } = {}) {
  return `#!/usr/bin/env node
import { appendFileSync, existsSync, readFileSync } from "node:fs";
import http from "node:http";
import net from "node:net";
import { join } from "node:path";

const dataDir = process.env.ARDIA_DATA_DIR;
${handOff === null ? "" : `if (process.argv.includes("--headless=new") && existsSync(join(dataDir, "ArdiaControl.sock"))) {
  console.error("Ardia hand-off: " + ${JSON.stringify(headlessLine)} + process.argv.find((arg) => arg.startsWith("--user-data-dir=")));
  process.exit(${headlessExit});
}
if (existsSync(join(dataDir, "ArdiaControl.sock"))) {
  const url = process.argv.slice(2).find((arg) => arg.startsWith("http"));
  if (!url) {
    console.log("Ardia hand-off: Another Ardia is already running");
    process.exit(${handOff});
  }
  const reply = await new Promise((done) => {
    const peer = net.connect(join(dataDir, "ArdiaControl.sock"), () => peer.write(JSON.stringify({ id: 1, method: "open_url", params: { url } }) + "\\n"));
    let text = "";
    peer.setEncoding("utf8");
    peer.on("data", (chunk) => { text += chunk; if (text.includes("\\n")) { peer.end(); done(text); } });
    peer.on("error", () => done(""));
  });
  console.log("Ardia hand-off: " + reply.trim());
  process.exit(${handOff});
}`}
const session = JSON.parse(readFileSync(join(dataDir, "session.json"), "utf8"));
if (!session.settings.cliControl) process.exit(2);
const tabs = [];
const server = net.createServer((socket) => {
  let buf = "";
  socket.setEncoding("utf8");
  socket.on("data", (chunk) => {
    buf += chunk;
    let nl = buf.indexOf("\\n");
    while (nl >= 0) {
      const req = JSON.parse(buf.slice(0, nl));
      buf = buf.slice(nl + 1);
      appendFileSync(process.argv[1] + ".trace", req.method + "\\n");
      if (req.method === "hello") {
        socket.write(JSON.stringify({ id: req.id, result: { app: "Ardia", version: "0.2.50-nightly.9", protocol: 4 } }) + "\\n");
      } else if (req.method === "status") {
        socket.write(JSON.stringify({ id: req.id, result: { started: true, windows: 1, engine: "chromium" } }) + "\\n");
      } else if (req.method === "new_tab") {
        const tab = { id: "tab-1", url: req.params.url, title: "", loading: true };
        tabs.push(tab);
        http.get(req.params.url, (res) => {
          let html = "";
          res.setEncoding("utf8");
          res.on("data", (c) => { html += c; });
          res.on("end", () => {
            const match = html.match(/<title>([^<]+)<\\/title>/);
            tab.title = match ? match[1] : "";
            tab.loading = false;
          });
        });
        socket.write(JSON.stringify({ id: req.id, result: { tab: tab.id } }) + "\\n");
      } else if (req.method === "open_url") {
        tabs.push({ id: "tab-" + (tabs.length + 1), url: req.params.url, title: "", loading: false });
        socket.write(JSON.stringify({ id: req.id, result: { opened: true } }) + "\\n");
      } else if (req.method === "list_tabs") {
        socket.write(JSON.stringify({ id: req.id, result: tabs }) + "\\n");
      } else if (req.method === "quit") {
        if (!${replyToQuit}) process.exit(${quitExit});
        socket.end(JSON.stringify({ id: req.id, result: { quitting: ${quitting} } }) + "\\n");
        server.close(() => process.exit(${quitExit}));
      }
      nl = buf.indexOf("\\n");
    }
  });
});
server.listen(join(dataDir, "ArdiaControl.sock"));
`;
}

test("parseArgs validates required flags and options", () => {
  const parsed = parseArgs(["--app", "/tmp/app", "--out", "/tmp/out", "--expected-version", "0.2.50", "--timeout-seconds", "30", "--no-xvfb", "--require-ubo", "--layout-only"]);
  assert.equal(parsed.expectedVersion, "0.2.50");
  assert.equal(parsed.timeoutSeconds, 30);
  assert.equal(parsed.xvfb, false);
  assert.equal(parsed.requireUbo, true);
  assert.equal(parsed.layoutOnly, true);
  assert.equal(parsed.compositor, false);
  assert.equal(parseArgs(["--app", "/tmp/app", "--out", "/tmp/out", "--compositor"]).compositor, true);
  assert.equal(parsed.allowUnpainted, false);
  assert.equal(parseArgs(["--app", "/tmp/app", "--out", "/tmp/out", "--allow-unpainted"]).allowUnpainted, true);
  assert.throws(() => parseArgs(["--out", "/tmp/out"]), /exactly one of --app and --package/);
  assert.throws(() => parseArgs(["--app", "/tmp/a", "--package", "/tmp/b.tar.xz", "--out", "/tmp/out"]), /exactly one/);
  assert.throws(() => parseArgs(["--app", "/tmp/a"]), /--out is required/);
  assert.throws(() => parseArgs(["--app", "/tmp/a", "--out", "/tmp/out", "--timeout-seconds", "0"]), /positive number/);
});

test("checkLayout requires chrome and libardia_app.so and refuses retired ardia-ui", (t) => {
  const dir = makeTempDir(t);
  const runtime = join(dir, "lib/ardia");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "chrome"), "bin");
  writeFileSync(join(runtime, "libardia_app.so"), "so");

  const layout = resolveAppLayout(dir);
  const info = checkLayout(layout);
  assert.equal(info.hasUbo, false);
  assert.equal(info.hasPluginHost, false);
  assert.throws(() => checkLayout(layout, { requireUbo: true }), /Resources\/Extensions\/ublock\/manifest\.json/);

  mkdirSync(join(runtime, "Resources/Extensions/ublock"), { recursive: true });
  writeFileSync(join(runtime, "Resources/Extensions/ublock/manifest.json"), '{"manifest_version":2,"key":"k"}');
  assert.equal(checkLayout(layout, { requireUbo: true }).hasUbo, true);

  mkdirSync(join(runtime, "ardia-ui"), { recursive: true });
  assert.throws(() => checkLayout(layout), /retired ardia-ui/);
  rmSync(join(runtime, "ardia-ui"), { recursive: true, force: true });

  rmSync(join(runtime, "libardia_app.so"));
  assert.throws(() => checkLayout(layout), /no libardia_app\.so/);
});

test("runSmoke exercises hello, status, new_tab, list_tabs and quit over ArdiaControl.sock", async (t) => {
  const dir = makeTempDir(t);
  const runtime = join(dir, "app/lib/ardia");
  const out = join(dir, "out");
  mkdirSync(join(runtime, "Resources/Extensions/ublock"), { recursive: true });
  writeFileSync(join(runtime, "libardia_app.so"), "so");
  writeFileSync(join(runtime, "Resources/Extensions/ublock/manifest.json"), '{"manifest_version":2,"key":"k"}');

  const fakeLauncher = fakeApp();
  writeFileSync(join(runtime, "chrome"), fakeLauncher, "utf8");
  chmodSync(join(runtime, "chrome"), 0o755);

  const res = await runSmoke({
    app: join(dir, "app"),
    pkg: null,
    out,
    expectedVersion: "0.2.50-nightly.9",
    timeoutSeconds: 15,
    requireUbo: true,
    layoutOnly: false,
    xvfb: false,
    noSandbox: false,
    sampleScreen: paintedScreen,
  });
  assert.equal(res.ok, true);
  assert.ok(existsSync(join(out, "smoke-gpui.md")));
  const summary = readFileSync(join(out, "smoke-gpui.md"), "utf8");
  assert.match(summary, /hello -> Ardia 0\.2\.50-nightly\.9 \(protocol 4\)/);
  assert.match(summary, /title='Ardia GPUI Smoke'/);
  assert.match(summary, /page painted -> 40001 px of rgb\(255,0,255\) on the 1280x1024 screen/);
  assert.match(summary, /quit -> exited cleanly with code 0/);
  assert.doesNotMatch(summary, /second launch/);
});

function handingOffApp(dir, secondExit, name = "ardia", headlessExit = 21, headlessLine = undefined) {
  const runtime = join(dir, "app/lib/ardia");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "libardia_app.so"), "so");
  writeFileSync(join(runtime, name), fakeApp(0, { handOff: secondExit, headlessExit, headlessLine }), "utf8");
  chmodSync(join(runtime, name), 0o755);
  return join(dir, "app");
}

test("an engine with the hand-off gets a second launch, with the singleton socket gone, that must hand its link to the running Ardia", async (t) => {
  const dir = makeTempDir(t);
  const out = join(dir, "out");
  const res = await runSmoke(crashOptions(handingOffApp(dir, 0), out, join(dir, "no-gdb")));
  assert.equal(res.ok, true);
  assert.ok(res.results.some((line) => /PASS {2}second launch with the singleton socket gone -> handed http:\/\/127\.0\.0\.1:\d+\/\S*\?second-launch to the running Ardia \(tab-2\), exit 0/.test(line)), res.results.join("\n"));
  assert.ok(res.results.some((line) => /PASS {2}third launch after the hand-off released the singleton -> handed http:\/\/127\.0\.0\.1:\d+\/\S*\?third-launch to the running Ardia \(tab-3\), exit 0/.test(line)), res.results.join("\n"));
  assert.ok(res.results.some((line) => /PASS {2}launch without a link after the hand-off released the singleton -> reported the running Ardia, exit 0/.test(line)), res.results.join("\n"));
  assert.ok(res.results.some((line) => /PASS {2}headless launch on the running Ardia's profile -> refused with exit 21/.test(line)), res.results.join("\n"));
});

test("a headless launch that opens the running Ardia's profile instead of refusing it fails the smoke", async (t) => {
  const dir = makeTempDir(t);
  const out = join(dir, "out");
  await assert.rejects(runSmoke(crashOptions(handingOffApp(dir, 0, "ardia", 0), out, join(dir, "no-gdb"))), /a headless launch on the running Ardia's profile exited 0 instead of refusing it/);
});

test("a headless launch that exits 21 for any reason but the running Ardia's profile fails the smoke", async (t) => {
  const dir = makeTempDir(t);
  const out = join(dir, "out");
  const failedHandOff = handingOffApp(dir, 0, "ardia", 21, "Ardia didn't start because its control socket couldn't be reached, ");
  await assert.rejects(runSmoke(crashOptions(failedHandOff, out, join(dir, "no-gdb"))), /a headless launch on the running Ardia's profile exited 21 instead of refusing it/);
});

test("a raw build still named chrome gets no second launch, since Chromium would kill a chrome that left its singleton", async (t) => {
  const dir = makeTempDir(t);
  const out = join(dir, "out");
  const res = await runSmoke(crashOptions(handingOffApp(dir, 0, "chrome"), out, join(dir, "no-gdb")));
  assert.equal(res.ok, true);
  assert.ok(!res.results.some((line) => /PASS.*second launch/.test(line)), res.results.join("\n"));
  assert.ok(res.results.some((line) => /^SKIP {2}hand-off launches .* -> the browser is named chrome, and Chromium kills a running chrome/.test(line)), res.results.join("\n"));
});

test("a second launch that fails to hand off fails the smoke", async (t) => {
  const dir = makeTempDir(t);
  const out = join(dir, "out");
  await assert.rejects(runSmoke(crashOptions(handingOffApp(dir, 21), out, join(dir, "no-gdb"))), /second launch with the singleton socket gone exited 21/);
});

function smokeApp(dir) {
  const runtime = join(dir, "app/lib/ardia");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "libardia_app.so"), "so");
  writeFileSync(join(runtime, "chrome"), fakeApp(), "utf8");
  chmodSync(join(runtime, "chrome"), 0o755);
  return join(dir, "app");
}

test("a page that loads but never reaches the screen fails the smoke", async (t) => {
  const dir = makeTempDir(t);
  const out = join(dir, "out");
  await assert.rejects(
    runSmoke({ ...crashOptions(smokeApp(dir), out, join(dir, "no-gdb")), sampleScreen: blankScreen, paintSeconds: 1 }),
    /the loaded page never reached the screen: 0 px of rgb\(255,0,255\) on the 1280x1024 screen, need 40000/,
  );
  const report = JSON.parse(readFileSync(join(out, "results.json"), "utf8"));
  assert.equal(report.ok, false);
});

test("--allow-unpainted reports an unpainted page as a warning and the smoke still passes", async (t) => {
  const dir = makeTempDir(t);
  const out = join(dir, "out");
  const res = await runSmoke({ ...crashOptions(smokeApp(dir), out, join(dir, "no-gdb")), sampleScreen: blankScreen, paintSeconds: 1, allowUnpainted: true });
  assert.equal(res.ok, true);
  assert.ok(res.results.some((line) => /^WARN  the loaded page never reached the screen: .*\(allowed by --allow-unpainted\)$/.test(line)));
  assert.ok(res.results.includes("PASS  quit -> exited cleanly with code 0"));
});

test("the paint check keeps sampling until the page shows, and a screen it can't read fails even with --allow-unpainted", async () => {
  let calls = 0;
  const later = await waitForPaint({ DISPLAY: ":9" }, () => {
    calls += 1;
    return calls < 3 ? { width: 10, height: 10, matched: 0 } : { width: 10, height: 10, matched: PAINT_MIN_PIXELS };
  }, Date.now() + 5_000);
  assert.equal(later.painted, true);
  assert.equal(calls, 3);
  const broken = await waitForPaint({ DISPLAY: ":9" }, () => {
    throw new Error("XGetImage failed on :9");
  }, Date.now());
  assert.equal(broken.painted, false);
  for (const allowUnpainted of [false, true]) {
    assert.throws(() => paintVerdict(broken, allowUnpainted), /could not read the X screen to check the page painted: XGetImage failed on :9/);
  }
  let flaky = 0;
  const readOnce = await waitForPaint({ DISPLAY: ":9" }, () => {
    flaky += 1;
    if (flaky > 1) throw new Error("XGetImage failed on :9");
    return { width: 10, height: 10, matched: 0 };
  }, Date.now() + 700);
  assert.equal(readOnce.error, null);
  assert.match(paintVerdict(readOnce, true), /^WARN  the loaded page never reached the screen: 0 px/);
});

test("the X display is read from the processes xvfb-run started, not the one the smoke inherited", () => {
  const xvfbRun = "PATH=/usr/bin\0DISPLAY=:0\0ARDIA_SMOKE_RUN_ID=x\0";
  const chrome = "DISPLAY=:99\0XAUTHORITY=/tmp/xvfb-run.abc/Xauthority\0ARDIA_SMOKE_RUN_ID=x\0";
  assert.deepEqual(xDisplayOf([xvfbRun, chrome], { DISPLAY: ":0" }), { DISPLAY: ":99", XAUTHORITY: "/tmp/xvfb-run.abc/Xauthority" });
  assert.deepEqual(xDisplayOf(["DISPLAY=:99\0"], {}), { DISPLAY: ":99", XAUTHORITY: "" });
  assert.equal(xDisplayOf([xvfbRun], { DISPLAY: ":0" }), null);
  const staleInherited = { DISPLAY: ":99" };
  assert.deepEqual(xDisplayOf(["DISPLAY=:99\0ARDIA_SMOKE_RUN_ID=x\0", chrome], staleInherited), { DISPLAY: ":99", XAUTHORITY: "/tmp/xvfb-run.abc/Xauthority" });
  const xvfbServer = "DISPLAY=:0\0XAUTHORITY=/tmp/xvfb-run.abc/Xauthority\0ARDIA_SMOKE_RUN_ID=x\0";
  for (const environs of [[xvfbRun, xvfbServer, chrome], [chrome, xvfbServer, xvfbRun]]) {
    assert.deepEqual(xDisplayOf(environs, { DISPLAY: ":0" }), { DISPLAY: ":99", XAUTHORITY: "/tmp/xvfb-run.abc/Xauthority" });
  }
  assert.throws(() => sampleScreenWithX11(null), /no X display found for Ardia/);
});

function crashingApp(dir) {
  const runtime = join(dir, "app/lib/ardia");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "libardia_app.so"), "so");
  writeFileSync(join(runtime, "chrome"), "#!/usr/bin/env node\nprocess.exit(132);\n", "utf8");
  chmodSync(join(runtime, "chrome"), 0o755);
  return join(dir, "app");
}

function crashOptions(app, out, debuggerPath) {
  return { app, pkg: null, out, expectedVersion: null, timeoutSeconds: 15, requireUbo: false, layoutOnly: false, xvfb: false, noSandbox: false, debugger: debuggerPath, sampleScreen: paintedScreen };
}

test("an early crash runs Ardia once more under the debugger and keeps its backtrace", async (t) => {
  const dir = makeTempDir(t);
  const out = join(dir, "out");
  const fakeGdb = join(dir, "gdb");
  writeFileSync(fakeGdb, "#!/bin/sh\necho 'Program received signal SIGILL, Illegal instruction.'\necho '#0  0x00005555 in ardia::linux::LinuxAppHost::StartLibrary ()'\necho '#1  0x00005556 in ardia::StartLinuxAppHost ()'\nexit 1\n", "utf8");
  chmodSync(fakeGdb, 0o755);
  await assert.rejects(runSmoke(crashOptions(crashingApp(dir), out, fakeGdb)), /exited early \(code=132/);
  const summary = readFileSync(join(out, "smoke-gpui.md"), "utf8");
  assert.match(summary, /INFO  backtrace of the early exit \(crash-backtrace\.log\)/);
  assert.match(summary, /INFO    #0  0x00005555 in ardia::linux::LinuxAppHost::StartLibrary \(\)/);
  assert.match(readFileSync(join(out, "crash-backtrace.log"), "utf8"), /SIGILL/);
});

test("an early crash without a debugger says so instead of failing the report", async (t) => {
  const dir = makeTempDir(t);
  const out = join(dir, "out");
  await assert.rejects(runSmoke(crashOptions(crashingApp(dir), out, join(dir, "no-such-gdb"))), /exited early \(code=132/);
  assert.match(readFileSync(join(out, "smoke-gpui.md"), "utf8"), /INFO  no backtrace: .*no-such-gdb is not installed/);
});

test("the debugger runs a launcher script through bash and wraps in xvfb-run when asked", (t) => {
  const dir = makeTempDir(t);
  const script = join(dir, "ardia");
  writeFileSync(script, "#!/usr/bin/env bash\nexec chrome\n");
  const [command, args] = backtraceCommand({ debuggerPath: "gdb", launcher: script, args: ["--no-onboarding"], xvfb: true });
  assert.equal(command, "xvfb-run");
  assert.deepEqual(args.slice(-4), ["--args", "bash", script, "--no-onboarding"]);
  assert.ok(args.includes("gdb") && args.includes("bt 60") && args.includes("info registers") && args.includes("x/64gx $sp"));
  const binary = join(dir, "chrome");
  writeFileSync(binary, Buffer.from([0x7f, 0x45, 0x4c, 0x46]));
  const [direct, directArgs] = backtraceCommand({ debuggerPath: "gdb", launcher: binary, args: [], xvfb: false });
  assert.equal(direct, "gdb");
  assert.deepEqual(directArgs.slice(-2), ["--args", binary]);
  assert.equal(crashedBeforeSocket({ code: 132, signal: null }), true);
  assert.equal(crashedBeforeSocket({ code: null, signal: "SIGILL" }), true);
  assert.equal(crashedBeforeSocket({ code: 1, signal: null }), false);
});

test("an extracted .deb or .rpm root resolves to usr/lib/ardia and its ardia-launch", (t) => {
  const dir = makeTempDir(t);
  const runtime = join(dir, "usr/lib/ardia");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "chrome"), "bin");
  writeFileSync(join(runtime, "ardia-launch"), "#!/bin/sh\n");
  const layout = resolveAppLayout(dir);
  assert.equal(layout.runtime, runtime);
  assert.equal(layout.launcher, join(runtime, "ardia-launch"));
});

test("a directory where chrome or libardia_app.so belongs is not a valid layout", (t) => {
  const dir = makeTempDir(t);
  const runtime = join(dir, "lib/ardia");
  mkdirSync(join(runtime, "libardia_app.so"), { recursive: true });
  writeFileSync(join(runtime, "chrome"), "bin");
  assert.throws(() => checkLayout(resolveAppLayout(dir)), /has libardia_app\.so, but it is not a file/);
});

test("status and tab readiness use one rule before and after the deadline", () => {
  assert.equal(statusReady({ started: true, windows: 1 }), true);
  assert.equal(statusReady({ started: true }), false);
  assert.equal(statusReady({ started: "yes", windows: 2 }), false);
  assert.equal(statusReady({ started: true, windows: "1" }), false);
  const url = "http://127.0.0.1:1/smoke";
  const tab = { url, title: "Ardia GPUI Smoke", loading: false };
  assert.equal(tabLoaded(tab, url, 1), true);
  assert.equal(tabLoaded({ ...tab, url: "about:blank" }, url, 1), false);
  assert.equal(tabLoaded(tab, url, 0), false);
});

test("a launcher that can't be started still writes the report", async (t) => {
  const dir = makeTempDir(t);
  const runtime = join(dir, "app/lib/ardia");
  const out = join(dir, "out");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "libardia_app.so"), "so");
  writeFileSync(join(runtime, "chrome"), "not executable");
  chmodSync(join(runtime, "chrome"), 0o644);
  await assert.rejects(runSmoke(crashOptions(join(dir, "app"), out, join(dir, "no-gdb"))), /could not be started/);
  assert.equal(JSON.parse(readFileSync(join(out, "results.json"), "utf8")).ok, false);
});

test("a reply that isn't an object fails the request instead of crashing the smoke", async (t) => {
  const dir = makeTempDir(t);
  const runtime = join(dir, "app/lib/ardia");
  const out = join(dir, "out");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "libardia_app.so"), "so");
  writeFileSync(join(runtime, "chrome"), `#!/usr/bin/env node
const net = require("node:net");
const path = require("node:path");
const server = net.createServer((socket) => socket.on("data", () => socket.write("null\\n")));
server.listen(path.join(process.env.ARDIA_DATA_DIR, "ArdiaControl.sock"));
setTimeout(() => process.exit(0), 10000);
`, "utf8");
  chmodSync(join(runtime, "chrome"), 0o755);
  await assert.rejects(runSmoke(crashOptions(join(dir, "app"), out, join(dir, "no-gdb"))), /not an object: null/);
  assert.match(readFileSync(join(out, "smoke-gpui.md"), "utf8"), /FAIL  control socket sent a reply that is not an object/);
});

function alive(pid) {
  const listed = spawnSync("ps", ["-o", "stat=", "-p", String(pid)], { encoding: "utf8" });
  const state = listed.status === 0 ? listed.stdout.trim() : "";
  return state !== "" && !state.startsWith("Z");
}

test("a launcher that dies leaves no child of its process group running", async (t) => {
  const dir = makeTempDir(t, (folder) => killRecorded(join(folder, "child.pid")));
  const runtime = join(dir, "app/lib/ardia");
  const out = join(dir, "out");
  const pidFile = join(dir, "child.pid");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "libardia_app.so"), "so");
  writeFileSync(join(runtime, "chrome"), `#!/bin/sh\n"${process.execPath}" -e "setTimeout(() => {}, 60000)" &\necho $! > "${pidFile}"\nexit 132\n`, "utf8");
  chmodSync(join(runtime, "chrome"), 0o755);
  await assert.rejects(runSmoke(crashOptions(join(dir, "app"), out, join(dir, "no-gdb"))), /exited early \(code=132/);
  const child = Number(readFileSync(pidFile, "utf8"));
  assert.ok(child > 0);
  assert.equal(alive(child), false, `the launcher's child ${child} outlived the smoke`);
});

test("a debugger run past its deadline is stopped with every process it started, even one in its own process group", async (t) => {
  const dir = makeTempDir(t);
  const pidFile = join(dir, "child.pid");
  const launcher = join(dir, "chrome");
  writeFileSync(launcher, "#!/bin/sh\n");
  const slowGdb = join(dir, "gdb");
  writeFileSync(slowGdb, `#!/bin/sh\nperl -e 'setpgrp(0, 0); exec @ARGV' sleep 60 &\necho $! > "${pidFile}"\nsleep 60\n`, "utf8");
  chmodSync(slowGdb, 0o755);
  const childStarted = new Promise((done) => {
    const watcher = watch(dir, () => {
      if (existsSync(pidFile) && readFileSync(pidFile, "utf8").trim()) {
        watcher.close();
        done();
      }
    });
  });
  const lines = await captureBacktrace({ launcher, args: [], env: process.env, cwd: dir, xvfb: false }, slowGdb, dir, childStarted);
  assert.match(lines.join("\n"), /caught no frames/);
  assert.match(readFileSync(join(dir, "crash-backtrace.log"), "utf8"), /ran past its deadline and was stopped/);
  assert.equal(alive(Number(readFileSync(pidFile, "utf8"))), false);
});

test("a backtrace log that can't be written is reported instead of stopping the cleanup", async (t) => {
  const dir = makeTempDir(t);
  const launcher = join(dir, "chrome");
  writeFileSync(launcher, "#!/bin/sh\n");
  const quickGdb = join(dir, "gdb");
  writeFileSync(quickGdb, "#!/bin/sh\necho '#0  0x1 in crash ()'\n", "utf8");
  chmodSync(quickGdb, 0o755);
  const notAFolder = join(dir, "out-file");
  writeFileSync(notAFolder, "");
  const lines = await captureBacktrace({ launcher, args: [], env: process.env, cwd: dir, xvfb: false }, quickGdb, notAFolder);
  assert.match(lines.join("\n"), /INFO  could not write crash-backtrace\.log: /);
  assert.match(lines.join("\n"), /#0  0x1 in crash \(\)/);
});

test("a grandchild that starts its own session and is orphaned at once is still stopped", async (t) => {
  const dir = makeTempDir(t, (folder) => killRecorded(join(folder, "grandchild.pid")));
  const runtime = join(dir, "app/lib/ardia");
  const out = join(dir, "out");
  const pidFile = join(dir, "grandchild.pid");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "libardia_app.so"), "so");
  writeFileSync(join(runtime, "chrome"), `#!/bin/sh\nperl -e 'use POSIX; POSIX::setsid(); exec @ARGV' "${process.execPath}" -e "setTimeout(() => {}, 60000)" &\necho $! > "${pidFile}"\nexit 132\n`, "utf8");
  chmodSync(join(runtime, "chrome"), 0o755);
  await assert.rejects(runSmoke(crashOptions(join(dir, "app"), out, join(dir, "no-gdb"))), /exited early \(code=132/);
  const grandchild = Number(readFileSync(pidFile, "utf8"));
  assert.ok(grandchild > 0);
  assert.equal(alive(grandchild), false, `the orphaned grandchild ${grandchild} outlived the smoke`);
});

test("a backtrace written right before the debugger exits is read in full", async (t) => {
  const dir = makeTempDir(t);
  const launcher = join(dir, "chrome");
  writeFileSync(launcher, "#!/bin/sh\n");
  const chattyGdb = join(dir, "gdb");
  writeFileSync(chattyGdb, `#!/bin/sh\nperl -e 'print "x" x 1000000, "\\n"; print "#$_  0x$_ in frame$_ ()\\n" for 0..14'\n`, "utf8");
  chmodSync(chattyGdb, 0o755);
  const lines = await captureBacktrace({ launcher, args: [], env: process.env, cwd: dir, xvfb: false }, chattyGdb, dir);
  const frames = lines.filter((line) => /^INFO {4}#\d+ /.test(line));
  assert.equal(frames.length, 15, lines.slice(0, 3).join("\n"));
  assert.match(frames.at(-1), /#14  0x14 in frame14 \(\)/);
});

test("a child a process starts in a new session from its SIGTERM handler is stopped too", async (t) => {
  const dir = makeTempDir(t, (folder) => {
    killRecorded(join(folder, "term-child.pid"));
    killRecorded(join(folder, "term-spawner.pid"));
  });
  const runtime = join(dir, "app/lib/ardia");
  const out = join(dir, "out");
  const ready = join(dir, "ready");
  const childPidFile = join(dir, "term-child.pid");
  const spawnerPidFile = join(dir, "term-spawner.pid");
  const spawner = join(dir, "term-spawner.mjs");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "libardia_app.so"), "so");
  writeFileSync(
    spawner,
    [
      'import { spawn } from "node:child_process";',
      'import { writeFileSync } from "node:fs";',
      "const [ready, pidFile] = process.argv.slice(2);",
      'process.on("SIGTERM", () => {',
      '  const child = spawn(process.execPath, ["-e", "setTimeout(() => {}, 60000)"], { detached: true, stdio: "ignore" });',
      "  writeFileSync(pidFile, String(child.pid));",
      "  child.unref();",
      "  process.exit(0);",
      "});",
      'writeFileSync(ready, "ready\\n");',
      "setInterval(() => {}, 60000);",
      "",
    ].join("\n"),
    "utf8",
  );
  writeFileSync(
    join(runtime, "chrome"),
    `#!/bin/sh\nmkfifo "${ready}"\n"${process.execPath}" "${spawner}" "${ready}" "${childPidFile}" &\necho $! > "${spawnerPidFile}"\nread line < "${ready}"\nexit 132\n`,
    "utf8",
  );
  chmodSync(join(runtime, "chrome"), 0o755);
  await assert.rejects(runSmoke(crashOptions(join(dir, "app"), out, join(dir, "no-gdb"))), /exited early \(code=132/);
  const child = Number(readFileSync(childPidFile, "utf8"));
  assert.ok(child > 0);
  assert.equal(alive(child), false, `the child ${child} started from a SIGTERM handler outlived the smoke`);
});

function appWithLauncher(dir, app) {
  const runtime = join(dir, "app/lib/ardia");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "libardia_app.so"), "so");
  writeFileSync(join(runtime, "chrome"), app, "utf8");
  chmodSync(join(runtime, "chrome"), 0o755);
  writeFileSync(join(runtime, "ardia-launch"), `#!/usr/bin/env bash\nexec "${process.execPath}" "$(dirname "$0")/chrome" "$@"\n`, "utf8");
  chmodSync(join(runtime, "ardia-launch"), 0o755);
  return { app: join(dir, "app"), trace: join(runtime, "chrome.trace") };
}

function tracingGdb(dir, trace) {
  const gdb = join(dir, "gdb");
  writeFileSync(
    gdb,
    `#!/bin/sh\nwhile [ "$1" != "--args" ]; do shift; done\nshift\n: > "${trace}"\n"$@"\ncode=$?\nif [ "$code" -eq 139 ] && grep -qx hello "${trace}" && grep -qx quit "${trace}"; then echo "#0  0x2 in teardown_after_quit ()"; else echo "debugged run exited $code without hello and quit"; fi\n`,
    "utf8",
  );
  chmodSync(gdb, 0o755);
  return gdb;
}

test("a crash after quit reruns Ardia under the debugger, quits it over the socket, and keeps the backtrace", async (t) => {
  const dir = makeTempDir(t);
  const out = join(dir, "out");
  const { app, trace } = appWithLauncher(dir, fakeApp(139));
  await assert.rejects(runSmoke(crashOptions(app, out, tracingGdb(dir, trace))), /exited with code 139 \(signal=null\) after quit/);
  const summary = readFileSync(join(out, "smoke-gpui.md"), "utf8");
  assert.match(summary, /PASS  hello -> Ardia/);
  assert.match(summary, /INFO  rerunning Ardia under the debugger to catch the crash after quit/);
  assert.match(summary, /INFO    #0  0x2 in teardown_after_quit \(\)/);
  assert.deepEqual(readFileSync(trace, "utf8").trim().split("\n"), ["hello", "status", "quit"]);
});

test("a crash on receiving quit, before any reply, still reruns Ardia under the debugger", async (t) => {
  const dir = makeTempDir(t);
  const out = join(dir, "out");
  const { app, trace } = appWithLauncher(dir, fakeApp(139, { replyToQuit: false }));
  await assert.rejects(runSmoke(crashOptions(app, out, tracingGdb(dir, trace))));
  const summary = readFileSync(join(out, "smoke-gpui.md"), "utf8");
  assert.match(summary, /INFO  rerunning Ardia under the debugger to catch the crash after quit/);
  assert.match(summary, /INFO    #0  0x2 in teardown_after_quit \(\)/);
});

test("a quit reply whose quitting is not the boolean true fails the smoke even when Ardia exits 0", async (t) => {
  const dir = makeTempDir(t);
  const out = join(dir, "out");
  const { app } = appWithLauncher(dir, fakeApp(0, { quitting: '"false"' }));
  await assert.rejects(runSmoke(crashOptions(app, out, join(dir, "no-gdb"))), /quit did not return quitting=true: \{"quitting":"false"\}/);
});

test("a tab is only loaded once list_tabs says loading is false", () => {
  const url = "http://127.0.0.1:1/smoke";
  assert.equal(tabLoaded({ url, title: "Ardia GPUI Smoke" }, url, 1), false);
  assert.equal(tabLoaded({ url, title: "Ardia GPUI Smoke", loading: 0 }, url, 1), false);
  assert.equal(tabLoaded({ url, title: "Ardia GPUI Smoke", loading: false }, url, 1), true);
});

test("a package without the ardia binary or its launcher fails the layout check while a raw app directory keeps the chrome fallback", (t) => {
  const dir = makeTempDir(t);
  const root = join(dir, "ardia");
  const runtime = join(root, "lib/ardia");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "chrome"), "bin");
  writeFileSync(join(runtime, "libardia_app.so"), "so");
  writeFileSync(join(root, "install.sh"), "#!/bin/sh\n");
  const packaged = { format: "tar.xz", root, runtime, launcher: join(root, "bin/ardia") };
  assert.throws(() => checkLayout(packaged), /lib\/ardia' has no ardia$/);
  writeFileSync(join(runtime, "ardia"), "bin");
  assert.throws(() => checkLayout(packaged), /tar\.xz package has no launcher at .*bin\/ardia/);
  mkdirSync(join(root, "bin"));
  writeFileSync(join(root, "bin/ardia"), "#!/bin/sh\n");
  chmodSync(join(root, "bin/ardia"), 0o644);
  assert.throws(() => checkLayout(packaged), /launcher .*bin\/ardia is not executable/);
  chmodSync(join(root, "bin/ardia"), 0o755);
  assert.throws(() => checkLayout(packaged), /lib\/ardia\/chrome is not executable/);
  chmodSync(join(runtime, "chrome"), 0o755);
  assert.throws(() => checkLayout(packaged), /lib\/ardia\/chrome is not the script that runs ardia/);
  writeFileSync(join(runtime, "chrome"), '#!/bin/sh\nexec "$(dirname -- "$(readlink -f -- "$0")")/ardia" "$@"\n');
  assert.throws(() => checkLayout(packaged), /engine has no second-launch hand-off/);
  writeFileSync(join(runtime, "ardia"), "bin Ardia hand-off: bin");
  assert.equal(checkLayout(packaged).hasUbo, false);
  assert.equal(checkLayout(packaged).handsOff, true);
  rmSync(join(runtime, "chrome"));
  assert.throws(() => checkLayout(packaged), /has no .*lib\/ardia\/chrome, the path a browser from before the rename relaunches through/);
  writeFileSync(join(runtime, "chrome"), "bin");
  rmSync(join(root, "bin"), { recursive: true });
  assert.equal(resolveAppLayout(root).launcher, join(runtime, "ardia"));
  rmSync(join(runtime, "ardia"));
  assert.equal(resolveAppLayout(root).launcher, join(runtime, "chrome"));
  assert.equal(checkLayout(resolveAppLayout(root)).hasUbo, false);
});

test("the post-quit driver never sends quit once its deadline passes or it is cancelled", async (t) => {
  const dir = makeTempDir(t);
  const seen = [];
  const server = net.createServer((socket) => {
    socket.setEncoding("utf8");
    let buf = "";
    socket.on("data", (chunk) => {
      buf += chunk;
      for (let nl = buf.indexOf("\n"); nl >= 0; nl = buf.indexOf("\n")) {
        const req = JSON.parse(buf.slice(0, nl));
        buf = buf.slice(nl + 1);
        seen.push(req.method);
        const result = req.method === "hello" ? { app: "Ardia", protocol: 4 } : { started: false, windows: 0 };
        socket.write(JSON.stringify({ id: req.id, result }) + "\n");
      }
    });
  });
  t.after(() => server.close());
  server.listen(join(dir, "ArdiaControl.sock"));
  await once(server, "listening");
  assert.equal(await quitOnceReady(dir, { until: Date.now() + 700 }), false);
  assert.ok(seen.includes("status"));
  const cancel = new AbortController();
  const driving = quitOnceReady(dir, { signal: cancel.signal, until: Date.now() + 60_000 });
  cancel.abort();
  assert.equal(await driving, false);
  assert.equal(seen.includes("quit"), false);
});

test("an early debugger exit cancels the post-quit driver and waits for it", async (t) => {
  const dir = makeTempDir(t);
  const launcher = join(dir, "chrome");
  writeFileSync(launcher, "#!/bin/sh\n");
  const quickGdb = join(dir, "gdb");
  writeFileSync(quickGdb, "#!/bin/sh\nexit 0\n", "utf8");
  chmodSync(quickGdb, 0o755);
  let cancelled = false;
  const drive = (signal) => new Promise((settle) => signal.addEventListener("abort", () => {
    cancelled = true;
    settle();
  }));
  const lines = await captureBacktrace({ launcher, args: [], env: process.env, cwd: dir, xvfb: false }, quickGdb, dir, 60_000, drive);
  assert.equal(cancelled, true);
  assert.match(lines.join("\n"), /caught no frames/);
});

test("a recorded pid that now belongs to a different process is never signalled", async (t) => {
  const bystander = spawn(process.execPath, ["-e", "setTimeout(() => {}, 60000)"], { stdio: "ignore" });
  t.after(() => bystander.kill("SIGKILL"));
  const own = spawnSync("ps", ["-o", "pgid=", "-p", String(process.pid)], { encoding: "utf8" }).stdout.trim();
  let started = "first";
  const table = () => [
    { pid: process.pid, ppid: 1, pgid: Number(own), zombie: false, started: "self" },
    { pid: bystander.pid, ppid: process.pid, pgid: Number(own), zombie: false, started },
  ];
  const family = watchProcessFamily(bystander.pid, { table, everyMs: 60_000 });
  started = "reused";
  await family.stop(200);
  assert.equal(alive(bystander.pid), true);
});

test("a process group whose recorded members are all gone is never signalled, even when its number is in use", async (t) => {
  const bystander = spawn(process.execPath, ["-e", "setTimeout(() => {}, 60000)"], { stdio: "ignore", detached: true });
  t.after(() => bystander.kill("SIGKILL"));
  await once(bystander, "spawn");
  const own = Number(spawnSync("ps", ["-o", "pgid=", "-p", String(process.pid)], { encoding: "utf8" }).stdout.trim());
  let started = "first";
  const table = () => [
    { pid: process.pid, ppid: 1, pgid: own, zombie: false, started: "self" },
    { pid: bystander.pid, ppid: process.pid, pgid: bystander.pid, zombie: false, started },
  ];
  const family = watchProcessFamily(bystander.pid, { table, everyMs: 60_000 });
  started = "reused";
  await family.stop(200);
  assert.equal(alive(bystander.pid), true);
});

test("a process group is dropped once no tracked member is left in it, so a reused group number is never adopted", async (t) => {
  const bystander = spawn(process.execPath, ["-e", "setTimeout(() => {}, 60000)"], { stdio: "ignore", detached: true });
  t.after(() => bystander.kill("SIGKILL"));
  await once(bystander, "spawn");
  const own = Number(spawnSync("ps", ["-o", "pgid=", "-p", String(process.pid)], { encoding: "utf8" }).stdout.trim());
  const group = bystander.pid;
  const self = { pid: process.pid, ppid: 1, pgid: own, zombie: false, started: "self" };
  const leader = { pid: group, ppid: process.pid, pgid: group, zombie: false, started: "leader" };
  const child = { pid: 4_000_001, ppid: group, pgid: group, zombie: false, started: "child" };
  const stranger = { pid: group, ppid: 1, pgid: group, zombie: false, started: "stranger" };
  const snapshots = [[self, leader, child], [self, child], [self, stranger]];
  let poll = 0;
  const table = () => snapshots[Math.min(poll++, snapshots.length - 1)];
  const family = watchProcessFamily(group, { table, everyMs: 60_000 });
  family.note();
  await family.stop(200);
  assert.equal(alive(bystander.pid), true);
});

test("a /proc stat line gives the parent, group, zombie state and the start time in clock ticks, whatever the command name", () => {
  const tail = Array.from({ length: 17 }, (_, index) => String(index)).join(" ");
  const line = (state, started) => `4321 (odd) name (x)) ${state} 77 4321 4321 0 -1 4194560 ${tail.split(" ").slice(0, 12).join(" ")} ${started} 1000 200`;
  assert.deepEqual(parseProcStat(4321, line("S", "123456")), { pid: 4321, ppid: 77, pgid: 4321, zombie: false, started: "123456" });
  assert.equal(parseProcStat(4321, line("Z", "123456")).zombie, true);
  assert.equal(parseProcStat(4321, "4321 (cut"), null);
});

test("two processes started within the same second under one pid are told apart by their /proc start ticks", async (t) => {
  const bystander = spawn(process.execPath, ["-e", "setTimeout(() => {}, 60000)"], { stdio: "ignore", detached: true });
  t.after(() => bystander.kill("SIGKILL"));
  await once(bystander, "spawn");
  const own = Number(spawnSync("ps", ["-o", "pgid=", "-p", String(process.pid)], { encoding: "utf8" }).stdout.trim());
  let started = "880001";
  const table = () => [
    { pid: process.pid, ppid: 1, pgid: own, zombie: false, started: "1" },
    { pid: bystander.pid, ppid: process.pid, pgid: bystander.pid, zombie: false, started },
  ];
  const family = watchProcessFamily(bystander.pid, { table, everyMs: 60_000 });
  started = "880002";
  await family.stop(200);
  assert.equal(alive(bystander.pid), true);
});

test("a child whose readable environment lacks the run marker is never adopted", async (t) => {
  const bystander = spawn(process.execPath, ["-e", "setTimeout(() => {}, 60000)"], { stdio: "ignore", detached: true });
  t.after(() => bystander.kill("SIGKILL"));
  await once(bystander, "spawn");
  const own = Number(spawnSync("ps", ["-o", "pgid=", "-p", String(process.pid)], { encoding: "utf8" }).stdout.trim());
  const root = 4_000_002;
  const table = () => [
    { pid: process.pid, ppid: 1, pgid: own, zombie: false, started: "1" },
    { pid: root, ppid: process.pid, pgid: root, zombie: false, started: "2" },
    { pid: bystander.pid, ppid: root, pgid: bystander.pid, zombie: false, started: "3" },
  ];
  const marks = () => ({ marked: new Set([root]), unmarked: new Set([bystander.pid]) });
  const family = watchProcessFamily(root, { marker: "run", table, marks, everyMs: 60_000 });
  await family.stop(200);
  assert.equal(alive(bystander.pid), true);
});

const OUTPUT = { width: 1280, height: 1024 };
const PAGE_RECT = { x: 240, y: 100, width: 1000, height: 900 };
const FIELD_RECT = { x: PAGE_RECT.x + FIELD_BOX.x, y: PAGE_RECT.y + FIELD_BOX.y, width: FIELD_BOX.width, height: FIELD_BOX.height };

function script(path, body) {
  writeFileSync(path, `#!/usr/bin/env node\n${body}`, "utf8");
  chmodSync(path, 0o755);
  return path;
}

function fakeSway(dir, { globals = ["wl_seat", "zwlr_virtual_pointer_manager_v1"] } = {}) {
  return script(join(dir, "sway"), `import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import net from "node:net";
import { join } from "node:path";
const log = ${JSON.stringify(join(dir, "wayland.log"))};
const config = process.argv[process.argv.indexOf("-c") + 1];
const pick = (names) => Object.fromEntries(names.map((name) => [name, process.env[name] ?? null]));
writeFileSync(${JSON.stringify(join(dir, "sway.json"))}, JSON.stringify({ pid: process.pid, args: process.argv.slice(2), config: readFileSync(config, "utf8"), env: pick(["WLR_BACKENDS", "WLR_HEADLESS_OUTPUTS", "WLR_LIBINPUT_NO_DEVICES", "WLR_RENDERER", "XDG_RUNTIME_DIR", "DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"]) }));
const globals = ${JSON.stringify(globals)};
const string = (text) => {
  const bytes = Buffer.from(text + "\\0");
  const out = Buffer.alloc(4 + Math.ceil(bytes.length / 4) * 4);
  out.writeUInt32LE(bytes.length, 0);
  bytes.copy(out, 4);
  return out;
};
const word = (value) => {
  const out = Buffer.alloc(4);
  out.writeUInt32LE(value, 0);
  return out;
};
const message = (object, opcode, parts) => {
  const body = Buffer.concat(parts);
  return Buffer.concat([word(object), word(((8 + body.length) << 16) | opcode), body]);
};
const server = net.createServer((socket) => {
  let pending = Buffer.alloc(0);
  const kinds = new Map([[1, "wl_display"]]);
  socket.on("data", (data) => {
    pending = Buffer.concat([pending, data]);
    while (pending.length >= 8) {
      const size = pending.readUInt32LE(4) >>> 16;
      if (pending.length < size) break;
      const object = pending.readUInt32LE(0);
      const opcode = pending.readUInt32LE(4) & 0xffff;
      const body = pending.subarray(8, size);
      pending = pending.subarray(size);
      const kind = kinds.get(object);
      if (kind === "wl_display" && opcode === 1) {
        kinds.set(body.readUInt32LE(0), "wl_registry");
        globals.forEach((name, index) => socket.write(message(body.readUInt32LE(0), 0, [word(index + 1), string(name), word(3)])));
      } else if (kind === "wl_display" && opcode === 0) {
        socket.write(message(body.readUInt32LE(0), 0, [word(1)]));
      } else if (kind === "wl_registry" && opcode === 0) {
        const length = body.readUInt32LE(4);
        const name = body.toString("utf8", 8, 8 + length - 1);
        const at = 8 + Math.ceil(length / 4) * 4;
        kinds.set(body.readUInt32LE(at + 4), name);
        appendFileSync(log, "bind " + name + " v" + body.readUInt32LE(at) + "\\n");
      } else if (kind === "zwlr_virtual_pointer_manager_v1" && opcode === 0) {
        kinds.set(body.readUInt32LE(4), "zwlr_virtual_pointer_v1");
        appendFileSync(log, "create_virtual_pointer seat=" + kinds.get(body.readUInt32LE(0)) + "\\n");
      } else if (kind === "zwlr_virtual_pointer_v1" && opcode === 8) {
        appendFileSync(log, "destroy virtual pointer\\n");
      }
    }
  });
  socket.on("error", () => {});
});
const runtime = process.env.XDG_RUNTIME_DIR;
server.listen(join(runtime, "wayland-1"), () => writeFileSync(join(runtime, "sway-ipc." + process.getuid() + "." + process.pid + ".sock"), ""));
process.on("SIGTERM", () => process.exit(0));
setInterval(() => {}, 60000);
`);
}

function fakeSwaymsg(dir, { output = OUTPUT, clicks = 1 } = {}) {
  return script(join(dir, "swaymsg"), `import { appendFileSync, readFileSync } from "node:fs";
const args = process.argv.slice(2);
if (args.includes("get_outputs")) {
  console.log(JSON.stringify([{ name: "HEADLESS-1", active: true, scale: 1, rect: { x: 0, y: 0, width: ${output.width}, height: ${output.height} } }]));
  process.exit(0);
}
appendFileSync(${JSON.stringify(join(dir, "swaymsg.log"))}, JSON.stringify({ args, swaysock: process.env.SWAYSOCK, wayland: process.env.WAYLAND_DISPLAY }) + "\\n");
if (args.includes("press")) {
  const origin = readFileSync(${JSON.stringify(join(dir, "page-origin"))}, "utf8");
  for (let count = 1; count <= ${clicks}; count += 1) await fetch(origin + "/event?type=click&count=" + count + "&seq=" + (10 + count));
}
`);
}

function fakeWtype(dir, { times = 1, lateClick = false } = {}) {
  return script(join(dir, "wtype"), `import { appendFileSync, readFileSync } from "node:fs";
const args = process.argv.slice(2);
appendFileSync(${JSON.stringify(join(dir, "wtype.log"))}, JSON.stringify({ args, wayland: process.env.WAYLAND_DISPLAY, runtime: process.env.XDG_RUNTIME_DIR }) + "\\n");
const text = args.at(-1).repeat(${times});
const origin = readFileSync(${JSON.stringify(join(dir, "page-origin"))}, "utf8");
for (let index = 0; index < text.length; index += 1) {
  await fetch(origin + "/event?type=input&value=" + encodeURIComponent(text.slice(0, index + 1)) + "&seq=" + (100 + index));
}
if (${lateClick}) setTimeout(() => fetch(origin + "/event?type=click&count=2&seq=900"), 200);
`);
}

function fakeGrim(dir, { blank = false } = {}) {
  return script(join(dir, "grim"), `import { appendFileSync, writeFileSync } from "node:fs";
const args = process.argv.slice(2);
appendFileSync(${JSON.stringify(join(dir, "grim.log"))}, JSON.stringify(args) + "\\n");
const [width, height] = [${OUTPUT.width}, ${OUTPUT.height}];
const pixels = Buffer.alloc(width * height * 3, 30);
const fill = (rect, colour) => {
  for (let y = rect.y; y < rect.y + rect.height; y += 1) for (let x = rect.x; x < rect.x + rect.width; x += 1) pixels.set(colour, (y * width + x) * 3);
};
if (!${blank}) {
  fill(${JSON.stringify(PAGE_RECT)}, ${JSON.stringify(PAGE_COLOR)});
  fill(${JSON.stringify(FIELD_RECT)}, ${JSON.stringify(FIELD_COLOR)});
}
writeFileSync(args.at(-1), Buffer.concat([Buffer.from("P6\\n" + width + " " + height + "\\n255\\n"), pixels]));
`);
}

function waylandApp(dir, procRoot, { strayLibrary = false } = {}) {
  const runtime = join(dir, "app/lib/ardia");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "libardia_app.so"), "so");
  const app = fakeApp()
    .replace(
      "const tabs = [];",
      `import { mkdirSync, realpathSync, symlinkSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
appendFileSync(process.argv[1] + ".env", JSON.stringify({ wayland: process.env.WAYLAND_DISPLAY ?? null, socket: process.env.WAYLAND_SOCKET ?? null, display: process.env.DISPLAY ?? null, session: process.env.XDG_SESSION_TYPE, runtime: process.env.XDG_RUNTIME_DIR, args: process.argv.slice(2) }));
const proc = join(${JSON.stringify(procRoot)}, String(process.pid));
const library = realpathSync(join(dirname(process.argv[1]), "libwayland-client.so.0"));
mkdirSync(proc, { recursive: true });
symlinkSync(process.argv[1], join(proc, "exe"));
writeFileSync(join(proc, "cmdline"), process.argv[1] + "\\0--no-onboarding\\0");
writeFileSync(join(proc, "maps"), ["7f0000000000-7f0000020000 r-xp 00000000 08:01 1234 " + library, "7f0000020000-7f0000021000 r--p 00020000 08:01 1234 " + library${strayLibrary ? ', "7f2000000000-7f2000020000 r-xp 00000000 08:01 77 /usr/lib/x86_64-linux-gnu/libwayland-client.so.0.22.0"' : ""}, "7f1000000000-7f1000001000 r-xp 00000000 08:01 99 /usr/lib/x86_64-linux-gnu/libc.so.6", ""].join("\\n"));
const tabs = [];`,
    )
    .replace(
      "tab.loading = false;",
      `tab.loading = false;
            const origin = new URL(req.params.url).origin;
            writeFileSync(${JSON.stringify(join(dir, "page-origin"))}, origin);
            http.get(origin + "/event?type=ready&width=${PAGE_RECT.width}&height=${PAGE_RECT.height}&scale=1&seq=0");`,
    );
  writeFileSync(join(runtime, "chrome"), app, "utf8");
  chmodSync(join(runtime, "chrome"), 0o755);
  return runtime;
}

function waylandOptions(dir, out, procRoot, { sway = fakeSway(dir), swaymsg = fakeSwaymsg(dir), grim = fakeGrim(dir), wtype = fakeWtype(dir), frameTimeoutMs = 2_000 } = {}) {
  return { app: join(dir, "app"), pkg: null, out, expectedVersion: null, timeoutSeconds: 15, requireUbo: false, layoutOnly: false, xvfb: true, wayland: true, noSandbox: false, sway, swaymsg, grim, wtype, procRoot, frameTimeoutMs };
}

function withEnv(t, values) {
  const previous = Object.fromEntries(Object.keys(values).map((name) => [name, process.env[name]]));
  Object.assign(process.env, values);
  t.after(() => {
    for (const [name, value] of Object.entries(previous)) {
      if (value === undefined) delete process.env[name];
      else process.env[name] = value;
    }
  });
}

test("parseArgs takes --wayland", () => {
  assert.equal(parseArgs(["--app", "/tmp/app", "--out", "/tmp/out"]).wayland, false);
  assert.equal(parseArgs(["--app", "/tmp/app", "--out", "/tmp/out", "--wayland"]).wayland, true);
});

test("on X11 the launch pins the X11 platform and hides any Wayland session, including an inherited WAYLAND_SOCKET", () => {
  const launch = displayLaunch({ xvfb: true, noSandbox: true }, "/opt/ardia/bin/ardia", { WAYLAND_DISPLAY: "wayland-0", WAYLAND_SOCKET: "5", DISPLAY: ":5", KEEP: "1" });
  assert.equal(launch.command, "xvfb-run");
  assert.deepEqual(launch.args, ["-a", "-s", "-screen 0 1280x1024x24", "/opt/ardia/bin/ardia", "--no-onboarding", "--ozone-platform=x11", "--no-sandbox"]);
  assert.equal(launch.env.WAYLAND_DISPLAY, undefined);
  assert.equal("WAYLAND_SOCKET" in launch.env, false);
  assert.equal(launch.env.XDG_SESSION_TYPE, "x11");
  assert.equal(launch.env.DISPLAY, ":5");
  assert.equal(launch.env.KEEP, "1");
  assert.equal(launch.xvfb, true);
});

test("on Wayland the launch has no X display or inherited WAYLAND_SOCKET and leaves the platform to the launcher", () => {
  const launch = displayLaunch({ xvfb: true, wayland: { name: "wayland-1", runtimeDir: "/run/w" } }, "/opt/ardia/bin/ardia", { DISPLAY: ":5", WAYLAND_SOCKET: "3", ARDIA_OZONE_PLATFORM: "x11" });
  assert.equal(launch.command, "/opt/ardia/bin/ardia");
  assert.deepEqual(launch.args, ["--no-onboarding"]);
  assert.equal(launch.env.WAYLAND_DISPLAY, "wayland-1");
  assert.equal(launch.env.XDG_RUNTIME_DIR, "/run/w");
  assert.equal(launch.env.XDG_SESSION_TYPE, "wayland");
  assert.equal("DISPLAY" in launch.env, false);
  assert.equal("WAYLAND_SOCKET" in launch.env, false);
  assert.equal("ARDIA_OZONE_PLATFORM" in launch.env, false);
  assert.equal(launch.xvfb, false);
});

test("sway runs headless on pixman with a 1280x1024 output, no Xwayland and no inherited display", () => {
  assert.match(swayConfig(), /^output \* mode 1280x1024 position 0 0 scale 1$/m);
  assert.match(swayConfig(), /^xwayland disable$/m);
  const env = swayEnv("/run/s", { DISPLAY: ":1", WAYLAND_DISPLAY: "wayland-0", WAYLAND_SOCKET: "4", SWAYSOCK: "/x", WLR_HEADLESS_OUTPUTS: "2", KEEP: "1" });
  assert.deepEqual([env.WLR_BACKENDS, env.WLR_HEADLESS_OUTPUTS, env.WLR_LIBINPUT_NO_DEVICES, env.WLR_RENDERER, env.XDG_RUNTIME_DIR, env.KEEP], ["headless", "1", "1", "pixman", "/run/s", "1"]);
  for (const name of ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET", "SWAYSOCK"]) assert.equal(name in env, false, name);
});

test("sway starts in a private runtime folder, proves its output size over IPC and stops with its process group", async (t) => {
  const dir = makeTempDir(t);
  const runtime = join(dir, "run");
  const sway = await startSway(runtime, { command: fakeSway(dir), swaymsg: fakeSwaymsg(dir) });
  t.after(() => sway.stop());
  assert.equal(sway.name, "wayland-1");
  assert.match(sway.ipc, /sway-ipc\.\d+\.\d+\.sock$/);
  assert.deepEqual(sway.output, { name: "HEADLESS-1", x: 0, y: 0, width: 1280, height: 1024, scale: 1 });
  assert.equal(statSync(runtime).mode & 0o777, 0o700);
  const seen = JSON.parse(readFileSync(join(dir, "sway.json"), "utf8"));
  assert.deepEqual(seen.args, ["-c", join(runtime, "sway.config")]);
  assert.equal(seen.env.WLR_BACKENDS, "headless");
  assert.equal(seen.env.WLR_HEADLESS_OUTPUTS, "1");
  assert.equal(seen.env.XDG_RUNTIME_DIR, runtime);
  const pid = Number(/sway-ipc\.\d+\.(\d+)\.sock$/.exec(sway.ipc)[1]);
  assert.equal(alive(pid), true);
  await sway.stop();
  await sway.stop();
  assert.equal(alive(pid), false);
});

test("a sway that exits, never serves its display, or shows the wrong output size fails with what it said", async (t) => {
  const dir = makeTempDir(t);
  const swaymsg = fakeSwaymsg(dir);
  const exits = script(join(dir, "sway-exits"), 'console.error("[backend/backend.c] Failed to create backend");\nprocess.exit(4);\n');
  await assert.rejects(startSway(join(dir, "a"), { command: exits, swaymsg }), /sway exited before serving a Wayland display \(code=4, signal=null\): \[backend\/backend\.c\] Failed to create backend/);
  const silent = script(join(dir, "sway-silent"), "setInterval(() => {}, 60000);\n");
  await assert.rejects(startSway(join(dir, "b"), { command: silent, swaymsg, timeoutMs: 300 }), /sway did not serve a 1280x1024 Wayland output within 300 ms \(no output yet\)/);
  await assert.rejects(startSway(join(dir, "c"), { command: join(dir, "missing-sway"), swaymsg }), /sway exited before serving a Wayland display \(spawn .*ENOENT/);
  const wide = join(dir, "wide");
  mkdirSync(wide);
  await assert.rejects(startSway(join(dir, "d"), { command: fakeSway(dir), swaymsg: fakeSwaymsg(wide, { output: { width: 1920, height: 1080 } }), timeoutMs: 1_000 }), /sway did not serve a 1280x1024 Wayland output within 1000 ms \(1920x1080\)/);
});

test("the seat gets a virtual pointer from zwlr_virtual_pointer_manager_v1 for as long as it is held", async (t) => {
  const dir = makeTempDir(t);
  const sway = await startSway(join(dir, "run"), { command: fakeSway(dir), swaymsg: fakeSwaymsg(dir) });
  t.after(() => sway.stop());
  const pointer = await holdVirtualPointer(sway);
  assert.deepEqual(readFileSync(join(dir, "wayland.log"), "utf8").trim().split("\n"), ["bind wl_seat v1", `bind ${VIRTUAL_POINTER_MANAGER} v1`, "create_virtual_pointer seat=wl_seat"]);
  pointer.close();
  const destroyed = Date.now() + 5_000;
  while (!readFileSync(join(dir, "wayland.log"), "utf8").includes("destroy") && Date.now() < destroyed) await new Promise((done) => setTimeout(done, 20));
  assert.match(readFileSync(join(dir, "wayland.log"), "utf8"), /destroy virtual pointer/);

  const bare = join(dir, "bare");
  mkdirSync(bare);
  const plain = await startSway(join(dir, "run2"), { command: fakeSway(bare, { globals: ["wl_seat"] }), swaymsg: fakeSwaymsg(bare) });
  t.after(() => plain.stop());
  await assert.rejects(holdVirtualPointer(plain), /could not give the seat a pointer: the compositor offers no zwlr_virtual_pointer_manager_v1/);
});

function frame(paint) {
  const pixels = Buffer.alloc(OUTPUT.width * OUTPUT.height * 3, 30);
  const fill = (rect, colour) => {
    for (let y = rect.y; y < rect.y + rect.height; y += 1) for (let x = rect.x; x < rect.x + rect.width; x += 1) pixels.set(colour, (y * OUTPUT.width + x) * 3);
  };
  paint(fill);
  return { ...OUTPUT, pixels };
}

test("the frame check finds the page's colour filling its viewport and its field where the page put it", () => {
  const viewport = { width: PAGE_RECT.width, height: PAGE_RECT.height, scale: 1 };
  const good = findPage(frame((fill) => {
    fill(PAGE_RECT, PAGE_COLOR);
    fill(FIELD_RECT, FIELD_COLOR);
  }), viewport);
  assert.equal(good.ok, true, good.why);
  assert.deepEqual([good.page.x, good.page.y, good.page.width, good.page.height], [PAGE_RECT.x, PAGE_RECT.y, PAGE_RECT.width, PAGE_RECT.height]);
  assert.deepEqual([good.field.x, good.field.y], [FIELD_RECT.x, FIELD_RECT.y]);
  assert.match(findPage(frame(() => {}), viewport).why, /shows none of the page's colour, so the page frame is blank/);
  assert.match(findPage(frame((fill) => fill({ ...PAGE_RECT, width: 500 }, PAGE_COLOR)), viewport).why, /spans 500x900 at \(240,100\), not the 1000x900 viewport/);
  const holed = findPage(frame((fill) => {
    fill(PAGE_RECT, PAGE_COLOR);
    fill(FIELD_RECT, FIELD_COLOR);
    fill({ x: 600, y: 400, width: 300, height: 300 }, [0, 0, 0]);
  }), viewport);
  assert.match(holed.why, /covers only 90\.0% of its 1000x900 viewport/);
  const moved = findPage(frame((fill) => {
    fill(PAGE_RECT, PAGE_COLOR);
    fill({ ...FIELD_RECT, x: FIELD_RECT.x + 20 }, FIELD_COLOR);
  }), viewport);
  assert.match(moved.why, /the page's field is 400x80 at \(300,140\), not 400x80 at \(280,140\)/);
  const scaled = findPage(frame((fill) => {
    fill({ x: 0, y: 0, width: 1200, height: 1000 }, PAGE_COLOR);
    fill({ x: 80, y: 80, width: 800, height: 160 }, FIELD_COLOR);
  }), { width: 600, height: 500, scale: 2 });
  assert.equal(scaled.ok, true, scaled.why);
});

test("the smoke page paints the colours and field the frame check looks for", () => {
  assert.match(SMOKE_PAGE, /<title>Ardia GPUI Smoke<\/title>/);
  assert.match(SMOKE_PAGE, /background: rgb\(255, 0, 255\)/);
  assert.match(SMOKE_PAGE, new RegExp(`left: ${FIELD_BOX.x}px; top: ${FIELD_BOX.y}px; width: ${FIELD_BOX.width}px; height: ${FIELD_BOX.height}px`));
  for (const type of ["click", "input", "ready"]) assert.ok(SMOKE_PAGE.includes(`type: "${type}"`), type);
});

test("grim's PPM is read and the saved PNG holds the same pixels", () => {
  const pixels = Buffer.from([255, 0, 255, 0, 0, 0, 1, 2, 3, 255, 255, 0]);
  const image = parsePpm(Buffer.concat([Buffer.from("P6\n# grim\n2 2\n255\n"), pixels]));
  assert.deepEqual([image.width, image.height], [2, 2]);
  assert.deepEqual([...image.pixels], [...pixels]);
  assert.throws(() => parsePpm(Buffer.from("P3\n2 2\n255\n")), /not an 8-bit binary PPM/);
  assert.throws(() => parsePpm(Buffer.concat([Buffer.from("P6\n2 2\n255\n"), pixels.subarray(0, 6)])), /holds 6 bytes of pixels, not 12/);
  const png = encodePng(image);
  assert.deepEqual([...png.subarray(0, 8)], [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  const idatAt = png.indexOf("IDAT");
  const raw = inflateSync(png.subarray(idatAt + 4, idatAt + 4 + png.readUInt32BE(idatAt - 4)));
  assert.deepEqual([...raw], [0, ...pixels.subarray(0, 6), 0, ...pixels.subarray(6)]);
  assert.equal(png.readUInt32BE(png.length - 4), 0xae426082);
});

function procEntry(root, pid, { exe, args, maps }) {
  mkdirSync(join(root, String(pid)), { recursive: true });
  if (exe) symlinkSync(exe, join(root, String(pid), "exe"));
  writeFileSync(join(root, String(pid), "cmdline"), args.join("\0") + "\0");
  writeFileSync(join(root, String(pid), "maps"), maps.map((path, index) => `7f${index}000000000-7f${index}000001000 r-xp 00000000 08:01 ${100 + index} ${path}`).join("\n") + "\n");
}

test("/proc maps prove the browser process loaded only the packaged libwayland-client", (t) => {
  const dir = makeTempDir(t);
  const runtime = join(dir, "lib/ardia");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "chrome"), "bin");
  writeFileSync(join(runtime, "libwayland-client.so.0"), "so");
  const chrome = realpathSync(join(runtime, "chrome"));
  const packaged = realpathSync(join(runtime, "libwayland-client.so.0"));
  const system = "/usr/lib/x86_64-linux-gnu/libwayland-client.so.0.22.0";
  assert.deepEqual(libwaylandPaths(`1-2 r-xp 0 08:01 3 ${packaged}\n1-2 r--p 0 08:01 3 ${packaged}\n1-2 r-xp 0 08:01 4 ${system} (deleted)\n1-2 rw-p 0 00:00 0 [heap]\n`), [packaged, system]);
  const proc = (name, entries) => {
    const root = join(dir, name);
    for (const [pid, entry] of Object.entries(entries)) procEntry(root, pid, entry);
    return root;
  };
  const healthy = proc("healthy", {
    10: { exe: chrome, args: [chrome, "--no-onboarding"], maps: [packaged, "/usr/lib/libc.so.6"] },
    11: { exe: chrome, args: [`${chrome} --type=renderer --lang=en-US`], maps: [packaged] },
    12: { exe: "/usr/bin/true", args: ["xdg-open"], maps: [system] },
    13: { exe: chrome, args: [chrome, "--type=zygote"], maps: [] },
  });
  const { browser, mapping } = checkWaylandMappings({ pids: [10, 11, 12, 13, 99], procRoot: healthy, chrome: join(runtime, "chrome"), library: join(runtime, "libwayland-client.so.0") });
  assert.equal(browser.pid, 10);
  assert.deepEqual(mapping.map((row) => row.pid), [10, 11, 12]);
  const check = (root, pids = [10, 11]) => () => checkWaylandMappings({ pids, procRoot: root, chrome: join(runtime, "chrome"), library: join(runtime, "libwayland-client.so.0") });
  const saying = (text) => (error) => error instanceof Error && error.message.includes(text);
  assert.throws(check(proc("two", { 10: { exe: chrome, args: [chrome], maps: [packaged, system] } }), [10]), saying(`browser process 10 maps ${packaged}, ${system}, not only the packaged`));
  assert.throws(check(proc("system", { 10: { exe: chrome, args: [chrome], maps: [system] } }), [10]), /browser process 10 maps .*libwayland-client\.so\.0\.22\.0, not only the packaged/);
  assert.throws(check(proc("none", { 10: { exe: chrome, args: [chrome], maps: [] } }), [10]), /browser process 10 maps no libwayland-client/);
  assert.throws(check(proc("renderers", { 11: { exe: chrome, args: [chrome, "--type=renderer"], maps: [packaged] } }), [11]), /shows 0 browser processes/);
  assert.throws(check(proc("stray", { 10: { exe: chrome, args: [chrome], maps: [packaged] }, 11: { exe: chrome, args: [chrome, "--type=gpu-process"], maps: [system] } })), /chrome process 11 maps .*0\.22\.0, not only the packaged/);
});

test("/proc maps match a packaged path with non-ASCII characters", (t) => {
  const dir = makeTempDir(t);
  const runtime = join(dir, "Ardia Bücher [ß]/lib/ardia");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "chrome"), "bin");
  writeFileSync(join(runtime, "libwayland-client.so.0"), "so");
  const chrome = realpathSync(join(runtime, "chrome"));
  const packaged = realpathSync(join(runtime, "libwayland-client.so.0"));
  const root = join(dir, "proc");
  procEntry(root, 10, { exe: chrome, args: [chrome], maps: [packaged] });
  const { browser } = checkWaylandMappings({ pids: [10], procRoot: root, chrome: join(runtime, "chrome"), library: join(runtime, "libwayland-client.so.0") });
  assert.deepEqual(browser.mapped, [packaged]);
});

test("the Wayland smoke runs Ardia on sway with no X display, sees its page drawn, clicks and types into it, and checks which libwayland it loaded", async (t) => {
  const dir = makeTempDir(t);
  const out = join(dir, "out");
  const procRoot = join(dir, "proc");
  const runtime = waylandApp(dir, procRoot);
  const options = waylandOptions(dir, out, procRoot);

  await assert.rejects(runSmoke(options), /has no libwayland-client\.so\.0, so this engine can't run pages natively on Wayland/);

  writeFileSync(join(runtime, "libwayland-client.so.0"), "so");
  withEnv(t, { DISPLAY: ":99", WAYLAND_DISPLAY: "wayland-9", WAYLAND_SOCKET: "7" });
  const res = await runSmoke(options);
  assert.equal(res.ok, true, res.results.join("\n"));
  const seen = JSON.parse(readFileSync(join(runtime, "chrome.env"), "utf8"));
  assert.equal(seen.wayland, "wayland-1");
  assert.equal(seen.socket, null);
  assert.equal(seen.display, null);
  assert.equal(seen.session, "wayland");
  assert.deepEqual(seen.args, ["--no-onboarding"]);
  const sway = JSON.parse(readFileSync(join(dir, "sway.json"), "utf8"));
  assert.deepEqual([sway.env.DISPLAY, sway.env.WAYLAND_DISPLAY, sway.env.WAYLAND_SOCKET], [null, null, null]);
  assert.equal(sway.env.XDG_RUNTIME_DIR, seen.runtime);
  assert.match(sway.config, /output \* mode 1280x1024/);
  const centre = [FIELD_RECT.x + FIELD_RECT.width / 2, FIELD_RECT.y + FIELD_RECT.height / 2].map(String);
  const swaymsg = readFileSync(join(dir, "swaymsg.log"), "utf8").trim().split("\n").map((line) => JSON.parse(line));
  assert.deepEqual(swaymsg.map((call) => call.args.slice(2)), [["seat", "-", "cursor", "set", ...centre], ["seat", "-", "cursor", "press", "button1"], ["seat", "-", "cursor", "release", "button1"]]);
  assert.ok(swaymsg.every((call) => call.args[0] === "-s" && call.args[1] === call.swaysock && call.wayland === "wayland-1"));
  const wtype = JSON.parse(readFileSync(join(dir, "wtype.log"), "utf8"));
  assert.deepEqual(wtype.args, ["-s", "1000", "-d", "30", TYPED_TEXT]);
  assert.equal(wtype.wayland, "wayland-1");
  assert.deepEqual(readFileSync(join(dir, "wayland.log"), "utf8").trim().split("\n"), ["bind wl_seat v1", `bind ${VIRTUAL_POINTER_MANAGER} v1`, "create_virtual_pointer seat=wl_seat", "destroy virtual pointer"]);
  const summary = readFileSync(join(out, "smoke-gpui.md"), "utf8");
  assert.match(summary, /PASS  headless sway serving wayland-1 on a 1280x1024 output \(HEADLESS-1\), with no X display/);
  assert.match(summary, /PASS  grim: the page's colour pattern fills its 1000x900 viewport at \(240,100\) on the 1280x1024 output, 100\.0% solid \(wayland-page\.png\)/);
  assert.match(summary, /PASS  pointer: swaymsg clicked the page's field at \(480,180\) through the seat's cursor and the page counted exactly 1 click/);
  assert.match(summary, /PASS  pointer: the page still counts exactly 1 click after the keyboard stage settled/);
  assert.match(summary, new RegExp(`PASS  keyboard: wtype typed '${TYPED_TEXT}' through a virtual keyboard and the focused field holds it exactly once \\(${TYPED_TEXT.length} input events\\)`));
  assert.match(summary, /PASS  \/proc maps: the browser process \d+ maps only the packaged libwayland-client\.so\.0/);
  assert.match(summary, /PASS  pages ran natively on Wayland \(wayland-1\)/);
  assert.match(summary, /PASS  quit -> exited cleanly with code 0/);
  const png = readFileSync(join(out, "wayland-page.png"));
  assert.equal(png.toString("latin1", 1, 4), "PNG");
  assert.equal(png.readUInt32BE(16), 1280);
  assert.ok(existsSync(join(out, "sway.log")));
});

async function failingWaylandSmoke(t, tools, pattern, { strayLibrary = false } = {}) {
  const dir = makeTempDir(t);
  const out = join(dir, "out");
  const procRoot = join(dir, "proc");
  const runtime = waylandApp(dir, procRoot, { strayLibrary });
  writeFileSync(join(runtime, "libwayland-client.so.0"), "so");
  await assert.rejects(runSmoke(waylandOptions(dir, out, procRoot, tools(dir))), pattern);
  const results = JSON.parse(readFileSync(join(out, "results.json"), "utf8"));
  assert.equal(results.ok, false);
  assert.ok(results.results.some((line) => line.startsWith("FAIL  ") && pattern.test(line)), results.results.join("\n"));
  assert.ok(existsSync(join(out, "sway.log")));
  return { dir, out, results };
}

test("a page that never draws fails the Wayland smoke and keeps the blank frame", async (t) => {
  const { out } = await failingWaylandSmoke(t, (dir) => ({ grim: fakeGrim(dir, { blank: true }), frameTimeoutMs: 300 }), /grim: the 1280x1024 output shows none of the page's colour, so the page frame is blank/);
  assert.ok(existsSync(join(out, "wayland-page.png")));
});

test("one click that reaches the page twice fails the Wayland smoke", async (t) => {
  await failingWaylandSmoke(t, (dir) => ({ swaymsg: fakeSwaymsg(dir, { clicks: 2 }) }), /pointer: one swaymsg click at \(480,180\) reached the page 2 times/);
});

test("a duplicate click that reaches the page late, during the keyboard stage, fails the Wayland smoke", async (t) => {
  await failingWaylandSmoke(t, (dir) => ({ wtype: fakeWtype(dir, { lateClick: true }) }), /pointer: one swaymsg click at \(480,180\) reached the page 2 times by the end of the keyboard stage/);
});

test("sway is stopped and its runtime folder removed even when sway.log can't be written", async (t) => {
  const dir = makeTempDir(t);
  const out = join(dir, "out");
  const procRoot = join(dir, "proc");
  const runtime = waylandApp(dir, procRoot);
  writeFileSync(join(runtime, "libwayland-client.so.0"), "so");
  mkdirSync(join(out, "sway.log"), { recursive: true });
  const res = await runSmoke(waylandOptions(dir, out, procRoot));
  const sway = JSON.parse(readFileSync(join(dir, "sway.json"), "utf8"));
  t.after(() => {
    if (alive(sway.pid)) process.kill(sway.pid, "SIGKILL");
  });
  assert.equal(res.ok, true, res.results.join("\n"));
  assert.ok(res.results.some((line) => line.startsWith("INFO  could not write sway.log: ")), res.results.join("\n"));
  const stopped = Date.now() + 5_000;
  while (alive(sway.pid) && Date.now() < stopped) await new Promise((done) => setTimeout(done, 20));
  assert.equal(alive(sway.pid), false);
  assert.equal(existsSync(sway.env.XDG_RUNTIME_DIR), false);
  assert.ok(existsSync(join(out, "results.json")));
});

test("a click that never reaches the page fails the Wayland smoke", async (t) => {
  await failingWaylandSmoke(t, (dir) => ({ swaymsg: fakeSwaymsg(dir, { clicks: 0 }) }), /waiting for the page to count a click/);
});

test("text the page sees twice fails the Wayland smoke", async (t) => {
  await failingWaylandSmoke(t, (dir) => ({ wtype: fakeWtype(dir, { times: 2 }) }), new RegExp(`keyboard: wtype typed '${TYPED_TEXT}' once, but the field holds '${TYPED_TEXT}${TYPED_TEXT}'`));
});

test("a browser process that also maps the system libwayland fails the Wayland smoke", async (t) => {
  await failingWaylandSmoke(t, () => ({}), /the browser process \d+ maps \/.*libwayland-client\.so\.0, \/usr\/lib\/x86_64-linux-gnu\/libwayland-client\.so\.0\.22\.0, not only the packaged/, { strayLibrary: true });
});

test("a compositor without a virtual pointer fails the Wayland smoke before clicking", async (t) => {
  const { dir } = await failingWaylandSmoke(t, (dir) => ({ sway: fakeSway(dir, { globals: ["wl_seat"] }) }), /could not give the seat a pointer: the compositor offers no zwlr_virtual_pointer_manager_v1/);
  assert.equal(existsSync(join(dir, "swaymsg.log")), false);
});

test("a composited launch runs the launcher through composited-start, which keeps its arguments", (t) => {
  const [command, args] = launchCommand({ launcher: "/opt/ardia/ardia", args: ["--no-onboarding"], xvfb: true, compositor: true });
  assert.equal(command, "xvfb-run");
  assert.deepEqual(args.slice(3), [COMPOSITED_START, "/opt/ardia/ardia", "--no-onboarding"]);
  assert.deepEqual(launchCommand({ launcher: "/opt/ardia/ardia", args: ["--x"], xvfb: true, compositor: false })[1].slice(3), ["/opt/ardia/ardia", "--x"]);
  assert.deepEqual(launchCommand({ launcher: "/opt/ardia/ardia", args: ["--x"], xvfb: false, compositor: false }), ["/opt/ardia/ardia", ["--x"]]);
  const dir = makeTempDir(t);
  const chrome = join(dir, "chrome");
  writeFileSync(chrome, Buffer.from([0x7f, 0x45, 0x4c, 0x46]));
  const [gdbCommand, gdbArgs] = backtraceCommand({ debuggerPath: "gdb", launcher: chrome, args: [], xvfb: true, compositor: true });
  assert.equal(gdbCommand, "xvfb-run");
  assert.deepEqual(gdbArgs.slice(3, 5), [COMPOSITED_START, "gdb"]);
  assert.deepEqual(gdbArgs.slice(-2), ["--args", chrome]);
});

function compositedSetup(t, compositorBody, launcherBody = "printf '%s|' \"$@\"", { screen = "0", owned = false } = {}) {
  const dir = makeTempDir(t);
  const bin = join(dir, "bin");
  mkdirSync(bin);
  const display = join(dir, "display");
  mkdirSync(display);
  writeFileSync(join(display, "screen"), screen);
  const owner = join(display, "owner");
  if (owned) writeFileSync(owner, "");
  const launched = join(dir, "launched");
  const marks = (body) => body.replaceAll("OWNED", owner).replaceAll("LAUNCHED", launched);
  const compositor = join(dir, "compositor");
  writeFileSync(join(bin, "xcompmgr"), `#!/bin/sh\nprintf '%s\\n' "$*" > "${compositor}.args"\necho $$ > "${compositor}.pid"\n${marks(compositorBody)}\n`, { mode: 0o755 });
  const launcher = join(dir, "launcher");
  writeFileSync(launcher, `#!/bin/sh\n${marks(launcherBody)}\n`, { mode: 0o755 });
  const [command, args] = launchCommand({ launcher, args: ["--a b", "-n"], xvfb: false, compositor: true });
  const env = { ...process.env, PATH: `${bin}:${process.env.PATH}`, COMPOSITED_START_SECONDS: "3", COMPOSITED_START_FAKE_DISPLAY: display };
  return { command, args, env, compositor, launched, display };
}

function compositedRun(t, compositorBody, launcherBody, options) {
  const setup = compositedSetup(t, compositorBody, launcherBody, options);
  const run = spawnSync(setup.command, setup.args, { encoding: "utf8", timeout: 20000, env: setup.env });
  return { run, ...setup };
}

async function appears(path, within = 10000) {
  const until = Date.now() + within;
  while (!existsSync(path) || readFileSync(path, "utf8").trim() === "") {
    if (Date.now() > until) throw new Error(`${path} never appeared`);
    await new Promise((done) => setTimeout(done, 20));
  }
  return Number(readFileSync(path, "utf8").trim());
}

async function compositedStart(t, compositorBody, launcherBody, options) {
  const setup = compositedSetup(t, compositorBody, launcherBody, options);
  const child = spawn(setup.command, setup.args, { env: setup.env, stdio: ["ignore", "pipe", "pipe"] });
  let stderr = "";
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => {
    stderr += chunk;
  });
  const ended = once(child, "exit").then(([code, signal]) => ({ code, signal, stderr }));
  t.after(() => child.kill("SIGKILL"));
  return { child, ended, ...setup };
}

async function endsWithin(ended, ms) {
  let timer;
  const late = new Promise((_, fail) => {
    timer = setTimeout(() => fail(new Error(`the wrapper didn't end within ${ms} ms`)), ms);
  });
  try {
    return await Promise.race([ended, late]);
  } finally {
    clearTimeout(timer);
  }
}

const TAKES_THE_SELECTION = ": > OWNED\nexec sleep 30";

test("a composited launch starts xcompmgr, waits for it to own the selection, then runs the launcher with its arguments", (t) => {
  const { run, compositor } = compositedRun(t, "sleep 0.3\n: > OWNED\nexec sleep 30");
  assert.equal(run.status, 0, run.stderr);
  assert.equal(run.stdout, "--a b|-n|");
  assert.equal(readFileSync(`${compositor}.args`, "utf8").trim(), "-n");
  assert.equal(alive(Number(readFileSync(`${compositor}.pid`, "utf8"))), false, "the compositor outlived the launch");
});

test("a compositing manager already on the display is used, not a second one", (t) => {
  const { run, compositor } = compositedRun(t, TAKES_THE_SELECTION, undefined, { owned: true });
  assert.equal(run.status, 0, run.stderr);
  assert.equal(run.stdout, "--a b|-n|");
  assert.equal(existsSync(`${compositor}.pid`), false, "xcompmgr started beside a running compositing manager");
});

test("a compositing manager the launch didn't start that leaves while it runs fails the launch", (t) => {
  const { run } = compositedRun(t, TAKES_THE_SELECTION, "rm -f OWNED", { owned: true });
  assert.equal(run.status, 71, run.stderr);
  assert.match(run.stderr, /went away while the command ran/);
});

test("the selection probed is the one of the display's default screen", (t) => {
  for (const screen of ["0", "1", "3"]) {
    const { run, display } = compositedRun(t, TAKES_THE_SELECTION, undefined, { screen });
    assert.equal(run.status, 0, `${screen}: ${run.stderr}`);
    assert.deepEqual([...new Set(readFileSync(join(display, "selections"), "utf8").trim().split("\n"))], [`_NET_WM_CM_S${screen}`]);
  }
});

test("a composited launch keeps the launcher's exit status, a signal's included, and still stops the compositor", (t) => {
  const failed = compositedRun(t, TAKES_THE_SELECTION, "exit 7");
  assert.equal(failed.run.status, 7, failed.run.stderr);
  assert.equal(alive(Number(readFileSync(`${failed.compositor}.pid`, "utf8"))), false);
  const trapped = compositedRun(t, TAKES_THE_SELECTION, "kill -TRAP $$");
  assert.equal(trapped.run.status, 128 + 5, trapped.run.stderr);
  assert.equal(crashedBeforeSocket({ code: trapped.run.status, signal: null }), true);
  assert.equal(alive(Number(readFileSync(`${trapped.compositor}.pid`, "utf8"))), false);
});

test("a composited launch fails instead of running uncomposited when the compositor never comes up", (t) => {
  const died = compositedRun(t, "exit 1");
  assert.equal(died.run.status, 70);
  assert.equal(died.run.stdout, "");
  assert.match(died.run.stderr, /xcompmgr exited before a compositing manager took _NET_WM_CM_S0/);
  const silent = compositedRun(t, "exec sleep 10");
  assert.equal(silent.run.status, 70);
  assert.equal(silent.run.stdout, "");
  assert.match(silent.run.stderr, /no compositing manager took _NET_WM_CM_S0 within 3 s/);
  assert.equal(alive(Number(readFileSync(`${silent.compositor}.pid`, "utf8"))), false);
});

test("a compositor that exits while the launcher runs stops the launcher and fails the launch", async (t) => {
  const waitsForTheLauncher = ": > OWNED\nfor attempt in $(seq 1 400); do [ -s LAUNCHED ] && exit 0; sleep 0.025; done\nexit 0";
  const run = await compositedStart(t, waitsForTheLauncher, "echo $$ > LAUNCHED\nexec sleep 30");
  const launcher = await appears(run.launched);
  const { code, stderr } = await endsWithin(run.ended, 8000);
  assert.equal(code, 71, stderr);
  assert.match(stderr, /xcompmgr exited while the command ran/);
  assert.equal(alive(launcher), false, "the launcher outlived its compositor");
});

test("a signal during startup ends the wrapper and stops the compositor it started", async (t) => {
  for (const [signal, number] of [["SIGTERM", 15], ["SIGINT", 2], ["SIGHUP", 1]]) {
    const run = await compositedStart(t, "exec sleep 30", "echo $$ > LAUNCHED");
    const compositor = await appears(`${run.compositor}.pid`);
    run.child.kill(signal);
    const { code, stderr } = await endsWithin(run.ended, 8000);
    assert.equal(code, 128 + number, `${signal}: ${stderr}`);
    assert.equal(alive(compositor), false, `${signal} left the compositor running`);
    assert.equal(existsSync(run.launched), false, `${signal} still started the launcher`);
  }
});

test("a signal while the launcher runs reaches it, SIGINT included, and the compositor is stopped after", async (t) => {
  for (const [signal, number] of [["SIGINT", 2], ["SIGTERM", 15], ["SIGHUP", 1]]) {
    const run = await compositedStart(t, TAKES_THE_SELECTION, "echo $$ > LAUNCHED\nexec sleep 30");
    const launcher = await appears(run.launched);
    const compositor = await appears(`${run.compositor}.pid`);
    run.child.kill(signal);
    const { code, stderr } = await endsWithin(run.ended, 8000);
    assert.equal(code, 128 + number, `${signal}: ${stderr}`);
    assert.equal(alive(launcher), false, `${signal} didn't reach the launcher`);
    assert.equal(alive(compositor), false, `${signal} left the compositor running`);
  }
});

const ON_PATH = (tool) => spawnSync("sh", ["-c", `command -v ${tool}`]).status === 0;
const REAL_X = ON_PATH("xvfb-run") && ON_PATH("xcompmgr") && ON_PATH("python3");
const NEEDS_REAL_X = { skip: !REAL_X && "needs xvfb-run, xcompmgr and python3 (the Linux workflow installs them)" };
const SELECTION_OWNED = `import ctypes, sys
x = ctypes.CDLL("libX11.so.6")
x.XOpenDisplay.restype = ctypes.c_void_p
x.XOpenDisplay.argtypes = [ctypes.c_char_p]
x.XDefaultScreen.argtypes = [ctypes.c_void_p]
x.XInternAtom.restype = ctypes.c_ulong
x.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
x.XGetSelectionOwner.restype = ctypes.c_ulong
x.XGetSelectionOwner.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
display = x.XOpenDisplay(None)
name = ("_NET_WM_CM_S%d" % x.XDefaultScreen(display)).encode()
sys.exit(0 if x.XGetSelectionOwner(display, x.XInternAtom(display, name, 0)) else 1)
`;

function onRealX(t, script, screens = "-screen 0 640x480x24") {
  const dir = makeTempDir(t);
  const probe = join(dir, "selection-owned.py");
  writeFileSync(probe, SELECTION_OWNED);
  const run = spawnSync("xvfb-run", ["-a", "-s", screens, "sh", "-c", script, COMPOSITED_START, probe], {
    encoding: "utf8",
    timeout: 90000,
    env: { ...process.env, COMPOSITED_START_SECONDS: "20" },
  });
  return { status: run.status, output: `${run.stdout ?? ""}${run.stderr ?? ""}` };
}

test("on a real X server the wrapper probes the default screen's selection, :N.1 and :N.01 alike", NEEDS_REAL_X, (t) => {
  for (const screen of ["1", "01"]) {
    const run = onRealX(t, `DISPLAY="\${DISPLAY%.*}.${screen}" exec "$0" sh -c 'python3 -I "$1" && printf "owned %s" "$DISPLAY"' sh "$1"`, "-screen 0 640x480x24 -screen 1 640x480x24");
    assert.equal(run.status, 0, `${screen}: ${run.output}`);
    assert.match(run.output, new RegExp(`owned :\\d+\\.${screen}`));
  }
});

test("on a real X server a compositor already running is reused, and one that restarts mid-run fails the launch", NEEDS_REAL_X, (t) => {
  const external = (launcher) =>
    onRealX(
      t,
      `xcompmgr -n & C=$!; export C; for attempt in $(seq 1 200); do python3 -I "$1" && break; sleep 0.05; done; "$0" sh -c '${launcher}' sh "$1"; status=$?; kill "$C" 2>/dev/null; exit "$status"`,
    );
  const steady = external('test -z "$(pgrep -P "$PPID" -x xcompmgr)" && python3 -I "$1"');
  assert.equal(steady.status, 0, steady.output);
  const restarted = external(
    'kill "$C"; for attempt in $(seq 1 200); do python3 -I "$1" || break; sleep 0.05; done; (xcompmgr -n &); for attempt in $(seq 1 200); do python3 -I "$1" && exit 0; sleep 0.05; done; exit 3',
  );
  assert.equal(restarted.status, 71, restarted.output);
  assert.match(restarted.output, /went away while the command ran \(it exited 0\)/);
});
