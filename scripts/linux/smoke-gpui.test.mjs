import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, watch, writeFileSync } from "node:fs";
import net from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { backtraceCommand, captureBacktrace, checkLayout, crashedBeforeSocket, parseArgs, parseProcStat, quitOnceReady, resolveAppLayout, RPM_REPOSITORY_FILES, runSmoke, statusReady, tabLoaded, watchProcessFamily } from "./smoke-gpui.mjs";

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

function fakeApp(quitExit = 0, { replyToQuit = true, quitting = "true" } = {}) {
  return `#!/usr/bin/env node
import { appendFileSync, readFileSync } from "node:fs";
import http from "node:http";
import net from "node:net";
import { join } from "node:path";

const dataDir = process.env.ARDIA_DATA_DIR;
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
  });
  assert.equal(res.ok, true);
  assert.ok(existsSync(join(out, "smoke-gpui.md")));
  const summary = readFileSync(join(out, "smoke-gpui.md"), "utf8");
  assert.match(summary, /hello -> Ardia 0\.2\.50-nightly\.9 \(protocol 4\)/);
  assert.match(summary, /title='Ardia GPUI Smoke'/);
  assert.match(summary, /quit -> exited cleanly with code 0/);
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
  return { app, pkg: null, out, expectedVersion: null, timeoutSeconds: 15, requireUbo: false, layoutOnly: false, xvfb: false, noSandbox: false, debugger: debuggerPath };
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

test("an .rpm without its dnf or zypper repository file fails the layout check", (t) => {
  const root = makeTempDir(t);
  const runtime = join(root, "usr/lib/ardia");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "chrome"), "bin");
  writeFileSync(join(runtime, "libardia_app.so"), "so");
  writeFileSync(join(runtime, "ardia-launch"), "#!/bin/sh\n");
  chmodSync(join(runtime, "ardia-launch"), 0o755);
  const packaged = { format: "rpm", root, runtime, launcher: join(runtime, "ardia-launch") };
  for (const repository of RPM_REPOSITORY_FILES) {
    assert.throws(() => checkLayout(packaged), new RegExp(`no /${repository.replaceAll(".", "\\.")}`));
    mkdirSync(join(root, repository, ".."), { recursive: true });
    writeFileSync(join(root, repository), "[ardia]\n");
  }
  assert.equal(checkLayout(packaged).hasUbo, false);
});

test("a package without its launcher fails the layout check while a raw app directory keeps the chrome fallback", (t) => {
  const dir = makeTempDir(t);
  const root = join(dir, "ardia");
  const runtime = join(root, "lib/ardia");
  mkdirSync(runtime, { recursive: true });
  writeFileSync(join(runtime, "chrome"), "bin");
  writeFileSync(join(runtime, "libardia_app.so"), "so");
  writeFileSync(join(root, "install.sh"), "#!/bin/sh\n");
  const packaged = { format: "tar.xz", root, runtime, launcher: join(root, "bin/ardia") };
  assert.throws(() => checkLayout(packaged), /tar\.xz package has no launcher at .*bin\/ardia/);
  mkdirSync(join(root, "bin"));
  writeFileSync(join(root, "bin/ardia"), "#!/bin/sh\n");
  chmodSync(join(root, "bin/ardia"), 0o644);
  assert.throws(() => checkLayout(packaged), /launcher .*bin\/ardia is not executable/);
  chmodSync(join(root, "bin/ardia"), 0o755);
  assert.equal(checkLayout(packaged).hasUbo, false);
  rmSync(join(root, "bin"), { recursive: true });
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
