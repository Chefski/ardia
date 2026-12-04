#!/usr/bin/env node
import { spawn, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { accessSync, chmodSync, constants, cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import http from "node:http";
import net from "node:net";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const USAGE = `usage: node scripts/linux/smoke-gpui.mjs (--app DIR | --package FILE) --out DIR [options]

Verifies a packaged Linux GPUI Ardia build end to end under Xvfb:
  1. Checks the layout (chrome, libardia_app.so, optional Resources/Extensions/ublock, no retired ardia-ui,
     and for an .rpm its dnf and zypper repository files).
  2. Launches Ardia with ARDIA_BACKGROUND=1 and a scratch ARDIA_DATA_DIR under xvfb-run.
  3. Connects to <data_dir>/ArdiaControl.sock and verifies:
     - hello (protocol 4, app Ardia, optional --expected-version)
     - status (started=true, windows>=1)
     - new_tab + list_tabs against a loopback HTTP server (title "Ardia GPUI Smoke", loading=false)
     - quit (quitting=true, clean exit code 0)
  4. Checks scratch-data/logs/launch.log for app start failures.
  When Ardia dies from a signal before opening its socket, it runs once more under gdb
  and writes the backtrace to crash-backtrace.log beside smoke-gpui.md.

Options:
  --app DIR              an extracted package root or runtime directory
  --package FILE         a .tar.xz, .deb, .rpm, or .AppImage package to extract and verify
  --out DIR              directory for smoke-gpui.md, results.json, logs, and scratch-data
  --expected-version V   require hello.version to equal V
  --timeout-seconds N    control socket startup deadline in seconds (default 90)
  --require-ubo          require Resources/Extensions/ublock/manifest.json in the runtime
  --layout-only          verify package extraction and layout only without launching Chromium
  --no-xvfb              run directly on the current DISPLAY instead of wrapping in xvfb-run
  --no-sandbox           pass --no-sandbox to Ardia
  -h, --help             show this help`;

export const SOCKET_NAME = "ArdiaControl.sock";
export const CONTROL_PROTOCOL = 4;
export const SMOKE_TITLE = "Ardia GPUI Smoke";

export function parseArgs(argv) {
  const options = {
    app: null,
    pkg: null,
    out: null,
    expectedVersion: "",
    timeoutSeconds: 90,
    requireUbo: false,
    layoutOnly: false,
    xvfb: true,
    noSandbox: false,
    help: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    const value = () => {
      const next = argv[i + 1];
      if (next === undefined || next.startsWith("--")) throw new Error(`${flag} needs a value`);
      i += 1;
      return next;
    };
    if (flag === "--app") options.app = resolve(value());
    else if (flag === "--package") options.pkg = resolve(value());
    else if (flag === "--out") options.out = resolve(value());
    else if (flag === "--expected-version") options.expectedVersion = value();
    else if (flag === "--timeout-seconds") {
      const parsed = Number(value());
      if (!Number.isFinite(parsed) || parsed <= 0) throw new Error("--timeout-seconds must be a positive number");
      options.timeoutSeconds = parsed;
    } else if (flag === "--require-ubo") options.requireUbo = true;
    else if (flag === "--layout-only") options.layoutOnly = true;
    else if (flag === "--no-xvfb") options.xvfb = false;
    else if (flag === "--no-sandbox") options.noSandbox = true;
    else if (flag === "-h" || flag === "--help") options.help = true;
    else throw new Error(`unknown argument ${flag}`);
  }
  if (options.help) return options;
  if (Boolean(options.app) === Boolean(options.pkg)) throw new Error("pass exactly one of --app and --package");
  if (!options.out) throw new Error("--out is required");
  return options;
}

export function seedSession(dataDir) {
  const session = {
    version: 2,
    profiles: {
      default: { id: "default", name: "Personal", color: "#007AFF", icon: null, createdAt: 1 },
    },
    profileOrder: ["default"],
    windows: [
      {
        id: "smoke-w1",
        profileId: "default",
        incognito: false,
        sidebarOpen: true,
        frame: [80, 80, 1080, 720],
        createdAt: 1,
        tabIds: [],
        activeTabIds: {},
      },
    ],
    windowOrder: ["smoke-w1"],
    focusedWindowId: "smoke-w1",
    tabs: [],
    groups: [],
    splits: [],
    closedTabs: [],
    closedWindows: [],
    closedGroups: [],
    cleanedTabs: [],
    settings: {
      defaultProfileId: "default",
      onboardingCompleted: true,
      cliControl: true,
      restoreSession: true,
      warnBeforeQuitting: false,
      warnBeforeClosingWindow: false,
      warnBeforeClosingLastTab: false,
    },
  };
  writeFileSync(join(dataDir, "session.json"), JSON.stringify(session, null, 2) + "\n", "utf8");
}

function runChecked(command, args, options = {}) {
  const res = spawnSync(command, args, { encoding: "utf8", ...options });
  if (res.error) throw res.error;
  if (res.status !== 0) {
    throw new Error(`${command} ${args.join(" ")} exited ${res.status}: ${(res.stderr || res.stdout || "").trim()}`);
  }
  return res;
}

export function unpackPackage(pkgPath, scratch) {
  if (!existsSync(pkgPath) || !statSync(pkgPath).isFile()) throw new Error(`no package at ${pkgPath}`);
  const name = basename(pkgPath);
  if (name.endsWith(".tar.xz")) {
    runChecked("tar", ["-xJf", pkgPath, "-C", scratch]);
    const root = join(scratch, "ardia");
    return { format: "tar.xz", root, runtime: join(root, "lib/ardia"), launcher: join(root, "bin/ardia") };
  }
  if (name.endsWith(".deb")) {
    const root = join(scratch, "deb");
    mkdirSync(root, { recursive: true });
    runChecked("dpkg-deb", ["-x", pkgPath, root]);
    return { format: "deb", root, runtime: join(root, "usr/lib/ardia"), launcher: join(root, "usr/lib/ardia/ardia-launch") };
  }
  if (name.endsWith(".rpm")) {
    const root = join(scratch, "rpm");
    mkdirSync(root, { recursive: true });
    runChecked("bash", ["-euo", "pipefail", "-c", 'rpm2cpio "$1" | cpio -idmu --quiet', "bash", pkgPath], { cwd: root });
    return { format: "rpm", root, runtime: join(root, "usr/lib/ardia"), launcher: join(root, "usr/lib/ardia/ardia-launch") };
  }
  if (name.endsWith(".AppImage")) {
    const copy = join(scratch, name);
    writeFileSync(copy, readFileSync(pkgPath));
    chmodSync(copy, 0o755);
    runChecked(copy, ["--appimage-extract"], { cwd: scratch });
    const root = join(scratch, "squashfs-root");
    return { format: "AppImage", root, runtime: join(root, "lib/ardia"), launcher: join(root, "AppRun") };
  }
  throw new Error(`unsupported Linux package format: ${name}`);
}

export function resolveAppLayout(appDir) {
  if (!existsSync(appDir) || !statSync(appDir).isDirectory()) throw new Error(`no app directory at ${appDir}`);
  const systemRuntime = join(appDir, "usr/lib/ardia");
  if (existsSync(join(systemRuntime, "chrome"))) {
    const launcher = existsSync(join(systemRuntime, "ardia-launch")) ? join(systemRuntime, "ardia-launch") : join(systemRuntime, "chrome");
    return { format: "dir", root: appDir, runtime: systemRuntime, launcher };
  }
  const nestedRuntime = join(appDir, "lib/ardia");
  if (existsSync(join(nestedRuntime, "chrome"))) {
    const launcher = existsSync(join(appDir, "bin/ardia"))
      ? join(appDir, "bin/ardia")
      : existsSync(join(nestedRuntime, "ardia-launch"))
        ? join(nestedRuntime, "ardia-launch")
        : join(nestedRuntime, "chrome");
    return { format: "dir", root: appDir, runtime: nestedRuntime, launcher };
  }
  if (existsSync(join(appDir, "chrome"))) {
    const launcher = existsSync(join(appDir, "ardia-launch")) ? join(appDir, "ardia-launch") : join(appDir, "chrome");
    return { format: "dir", root: appDir, runtime: appDir, launcher };
  }
  throw new Error(`'${appDir}' has no chrome, lib/ardia/chrome or usr/lib/ardia/chrome`);
}

export const RPM_REPOSITORY_FILES = ["etc/yum.repos.d/ardia.repo", "etc/zypp/repos.d/ardia.repo"];

export function checkLayout(layout, { requireUbo = false } = {}) {
  const chrome = join(layout.runtime, "chrome");
  const appLib = join(layout.runtime, "libardia_app.so");
  const legacyUi = join(layout.runtime, "ardia-ui");
  for (const [path, name] of [[chrome, "chrome"], [appLib, "libardia_app.so"]]) {
    if (!existsSync(path)) throw new Error(`'${layout.runtime}' has no ${name}`);
    if (!statSync(path).isFile()) throw new Error(`'${layout.runtime}' has ${name}, but it is not a file`);
  }
  if (existsSync(legacyUi)) throw new Error(`'${layout.runtime}' still contains retired ardia-ui`);
  if (layout.format === "tar.xz" && !existsSync(join(layout.root, "install.sh"))) {
    throw new Error(`'${layout.root}' has no install.sh`);
  }
  if (layout.format === "rpm") {
    for (const repository of RPM_REPOSITORY_FILES) {
      const path = join(layout.root, repository);
      if (!existsSync(path) || !statSync(path).isFile()) throw new Error(`the rpm package has no /${repository}, which subscribes it to Ardia's repository`);
    }
  }
  if (layout.format !== "dir") {
    if (!existsSync(layout.launcher) || !statSync(layout.launcher).isFile()) {
      throw new Error(`the ${layout.format} package has no launcher at ${layout.launcher}`);
    }
    try {
      accessSync(layout.launcher, constants.X_OK);
    } catch {
      throw new Error(`the ${layout.format} package's launcher ${layout.launcher} is not executable`);
    }
  }
  const uboManifest = join(layout.runtime, "Resources/Extensions/ublock/manifest.json");
  if (requireUbo && !existsSync(uboManifest)) {
    throw new Error(`'${layout.runtime}' has no Resources/Extensions/ublock/manifest.json`);
  }
  return {
    chrome,
    appLib,
    hasUbo: existsSync(uboManifest),
    hasPluginHost: existsSync(join(layout.runtime, "ardia-plugin-host")),
  };
}

class UnixControlClient {
  constructor(socket) {
    this.socket = socket;
    this.buffer = "";
    this.waiters = new Map();
    this.closed = false;
    socket.setEncoding("utf8");
    socket.on("data", (chunk) => {
      this.buffer += chunk;
      let newline = this.buffer.indexOf("\n");
      while (newline >= 0) {
        const line = this.buffer.slice(0, newline).trim();
        this.buffer = this.buffer.slice(newline + 1);
        if (line) this.onLine(line);
        newline = this.buffer.indexOf("\n");
      }
    });
    this.finishAll = (error) => {
      this.closed = true;
      for (const [, waiter] of this.waiters) waiter.reject(error);
      this.waiters.clear();
    };
    socket.on("error", (error) => this.finishAll(error));
    socket.on("close", () => this.finishAll(new Error("control socket closed before replying")));
  }

  onLine(line) {
    let reply;
    try {
      reply = JSON.parse(line);
    } catch {
      return;
    }
    if (!reply || typeof reply !== "object" || Array.isArray(reply)) {
      this.finishAll(new Error(`control socket sent a reply that is not an object: ${line.slice(0, 200)}`));
      this.socket.destroy();
      return;
    }
    const waiter = this.waiters.get(reply.id);
    if (!waiter) return;
    this.waiters.delete(reply.id);
    if (reply.error) {
      waiter.reject(new Error(`control method ${waiter.method} failed: ${reply.error.code} - ${reply.error.message}`));
    } else {
      waiter.resolve(reply.result);
    }
  }

  request(id, method, params, timeoutMs = 20_000) {
    if (this.closed) return Promise.reject(new Error(`control socket already closed before ${method}`));
    return new Promise((resolvePromise, rejectPromise) => {
      const timer = setTimeout(() => {
        this.waiters.delete(id);
        rejectPromise(new Error(`control socket timed out waiting for reply to ${method}`));
      }, timeoutMs);
      this.waiters.set(id, {
        method,
        resolve: (value) => {
          clearTimeout(timer);
          resolvePromise(value);
        },
        reject: (error) => {
          clearTimeout(timer);
          rejectPromise(error);
        },
      });
      this.socket.write(JSON.stringify({ id, method, params }) + "\n");
    });
  }

  close() {
    this.socket.destroy();
  }
}

function tryConnectUnix(socketPath) {
  return new Promise((resolvePromise, rejectPromise) => {
    const socket = net.createConnection(socketPath);
    const onError = (error) => {
      socket.destroy();
      rejectPromise(error);
    };
    socket.once("error", onError);
    socket.once("connect", () => {
      socket.off("error", onError);
      resolvePromise(new UnixControlClient(socket));
    });
  });
}

function startSmokeServer() {
  let smokeHits = 0;
  const server = http.createServer((req, res) => {
    if ((req.url || "").split("?")[0] === "/smoke") smokeHits += 1;
    const body = Buffer.from(`<!doctype html><html><head><title>${SMOKE_TITLE}</title></head><body>ok</body></html>`, "utf8");
    res.writeHead(200, { "Content-Type": "text/html; charset=utf-8", "Content-Length": body.length });
    res.end(body);
  });
  return new Promise((resolvePromise, rejectPromise) => {
    server.once("error", rejectPromise);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      resolvePromise({
        url: `http://127.0.0.1:${address.port}/smoke`,
        hits: () => smokeHits,
        close: () =>
          new Promise((done) => {
            server.close(() => done());
            server.closeAllConnections();
          }),
      });
    });
  });
}

export function backtraceCommand({ debuggerPath, launcher, args, xvfb }) {
  const script = readFileSync(launcher).subarray(0, 2).toString("latin1") === "#!";
  const target = script ? ["bash", launcher] : [launcher];
  const gdbArgs = [
    "-q", "-batch", "-nx",
    "-ex", "set pagination off",
    "-ex", "set confirm off",
    "-ex", "handle SIGPIPE SIGUSR1 SIGUSR2 nostop noprint pass",
    "-ex", "run",
    "-ex", "bt 60",
    "-ex", "x/3i $pc",
    "-ex", "info registers",
    "-ex", "x/64gx $sp",
    "--args", ...target, ...args,
  ];
  return xvfb ? ["xvfb-run", ["-a", "-s", "-screen 0 1280x1024x24", debuggerPath, ...gdbArgs]] : [debuggerPath, gdbArgs];
}

export function crashedBeforeSocket(exitInfo) {
  return Boolean(exitInfo && (exitInfo.signal || (exitInfo.code ?? 0) > 128));
}

export function parseProcStat(pid, text) {
  const close = text.lastIndexOf(")");
  if (close < 0) return null;
  const fields = text.slice(close + 2).trim().split(/\s+/);
  if (fields.length < 20) return null;
  const [ppid, pgid] = [Number(fields[1]), Number(fields[2])];
  if (![ppid, pgid].every(Number.isInteger)) return null;
  return { pid, ppid, pgid, zombie: fields[0] === "Z" || fields[0] === "X", started: fields[19] };
}

function procTable() {
  const rows = [];
  for (const name of readdirSync("/proc")) {
    if (!/^\d+$/.test(name)) continue;
    try {
      const row = parseProcStat(Number(name), readFileSync(`/proc/${name}/stat`, "latin1"));
      if (row) rows.push(row);
    } catch {}
  }
  return rows;
}

function psTable() {
  const listed = spawnSync("ps", ["-A", "-o", "pid=", "-o", "ppid=", "-o", "pgid=", "-o", "stat=", "-o", "lstart="], {
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  if (listed.status !== 0) return [];
  const rows = [];
  for (const line of listed.stdout.split("\n")) {
    const parts = line.trim().split(/\s+/);
    if (parts.length < 5) continue;
    const [pid, ppid, pgid] = parts.slice(0, 3).map(Number);
    if (![pid, ppid, pgid].every(Number.isInteger)) continue;
    rows.push({ pid, ppid, pgid, zombie: parts[3].startsWith("Z"), started: parts.slice(4).join(" ") });
  }
  return rows;
}

const HAS_PROC = process.platform === "linux" && existsSync("/proc/self/stat");

export function processTable() {
  return HAS_PROC ? procTable() : psTable();
}

export const RUN_MARKER = "ARDIA_SMOKE_RUN_ID";

export function environMarks(marker) {
  const marks = { marked: new Set(), unmarked: new Set() };
  if (!marker) return marks;
  const needle = `${RUN_MARKER}=${marker}`;
  if (HAS_PROC) {
    for (const name of readdirSync("/proc")) {
      if (!/^\d+$/.test(name) || Number(name) === process.pid) continue;
      let environ;
      try {
        environ = readFileSync(`/proc/${name}/environ`, "latin1");
      } catch {
        continue;
      }
      if (!environ) continue;
      (environ.split("\0").includes(needle) ? marks.marked : marks.unmarked).add(Number(name));
    }
    return marks;
  }
  const listed = spawnSync("ps", ["-E", "-ww", "-A", "-o", "pid=", "-o", "command="], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (listed.status !== 0) return marks;
  for (const line of listed.stdout.split("\n")) {
    const match = /^\s*(\d+)\s(.*)$/.exec(line);
    if (!match || Number(match[1]) === process.pid) continue;
    if (match[2].split(/\s+/).includes(needle)) marks.marked.add(Number(match[1]));
  }
  return marks;
}

export function markedPids(marker) {
  return [...environMarks(marker).marked];
}

export function watchProcessFamily(rootPid, { marker = null, everyMs = 500, table = processTable, marks = environMarks } = {}) {
  const members = new Map();
  const groups = new Set();
  let rows = [];
  let mine;
  let rootSeen = false;
  const note = () => {
    rows = table();
    const byPid = new Map(rows.map((row) => [row.pid, row]));
    mine = byPid.get(process.pid)?.pgid;
    for (const [pid, started] of members) {
      if (byPid.get(pid)?.started !== started) members.delete(pid);
    }
    for (const group of groups) {
      if (!rows.some((row) => row.pgid === group && members.get(row.pid) === row.started)) groups.delete(group);
    }
    const seen = marks(marker);
    const adopt = (row, vouched = false) => {
      if (!row || row.pid === process.pid || members.has(row.pid)) return false;
      if (!vouched && seen.unmarked.has(row.pid)) return false;
      members.set(row.pid, row.started);
      if (row.pgid !== mine && row.pgid > 1) groups.add(row.pgid);
      return true;
    };
    if (!rootSeen && byPid.has(rootPid)) {
      rootSeen = true;
      adopt(byPid.get(rootPid), true);
    }
    for (const pid of seen.marked) adopt(byPid.get(pid), true);
    for (const row of rows) {
      if (groups.has(row.pgid)) adopt(row);
    }
    const children = new Map();
    for (const row of rows) {
      if (!children.has(row.ppid)) children.set(row.ppid, []);
      children.get(row.ppid).push(row);
    }
    const queue = [...members.keys()];
    while (queue.length) {
      for (const row of children.get(queue.shift()) ?? []) {
        if (adopt(row)) queue.push(row.pid);
      }
    }
  };
  note();
  const timer = setInterval(note, everyMs);
  timer.unref();
  const signalled = new Set();
  const livingMembers = () => rows.filter((row) => !row.zombie && members.get(row.pid) === row.started);
  const signal = (name, onlyNew) => {
    const living = livingMembers();
    const reachable = new Set(living.map((row) => row.pgid).filter((group) => groups.has(group)));
    const targets = [
      ...[...reachable].map((group) => [-group, `g${group}`]),
      ...living.map((row) => [row.pid, `p${row.pid}@${row.started}`]),
    ];
    for (const [target, key] of targets) {
      if (onlyNew && signalled.has(key)) continue;
      signalled.add(key);
      try {
        process.kill(target, name);
      } catch {}
    }
  };
  const anyAlive = () => livingMembers().length > 0;
  return {
    note,
    async stop(graceMs = 5_000) {
      clearInterval(timer);
      const soft = Date.now() + graceMs;
      const hard = soft + 2_000;
      for (;;) {
        note();
        if (Date.now() > hard) return;
        if (!anyAlive()) {
          note();
          if (!anyAlive()) return;
          continue;
        }
        if (Date.now() < soft) signal("SIGTERM", true);
        else signal("SIGKILL", false);
        await waitTick(Date.now() < soft ? 100 : 50);
      }
    },
  };
}

export async function quitOnceReady(dataDir, { signal = null, until = Date.now() + 150_000 } = {}) {
  const socketPath = join(dataDir, SOCKET_NAME);
  const live = () => !signal?.aborted && Date.now() < until;
  while (live()) {
    if (existsSync(socketPath)) {
      let client = null;
      const abandon = () => client?.close();
      signal?.addEventListener("abort", abandon, { once: true });
      try {
        client = await tryConnectUnix(socketPath);
        if (!live()) return false;
        await client.request(1, "hello", { protocol: CONTROL_PROTOCOL });
        let status = null;
        while (live() && !statusReady(status)) {
          status = await client.request(2, "status", {});
          if (!statusReady(status)) await waitTick(250);
        }
        if (!live() || !statusReady(status)) return false;
        await client.request(3, "quit", {});
        return true;
      } catch {
      } finally {
        signal?.removeEventListener("abort", abandon);
        client?.close();
      }
    }
    await waitTick(250);
  }
  return false;
}

export function captureBacktrace(launch, debuggerPath, outRoot, deadline = 180_000, drive = null) {
  const [command, args] = backtraceCommand({ debuggerPath, launcher: launch.launcher, args: launch.args, xvfb: launch.xvfb });
  return new Promise((resolvePromise) => {
    let text = "";
    let settled = false;
    let stopping = null;
    const driver = new AbortController();
    let driving = Promise.resolve();
    const child = spawn(command, args, { cwd: launch.cwd, env: launch.env, detached: true, stdio: ["ignore", "pipe", "pipe"] });
    const family = child.pid ? watchProcessFamily(child.pid, { marker: launch.env?.[RUN_MARKER] }) : null;
    const drained = Promise.all([once(child.stdout, "close"), once(child.stderr, "close")]).catch(() => {});
    const finish = (lines) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolvePromise(lines);
    };
    const report = () => {
      const lines = [];
      try {
        writeFileSync(join(outRoot, "crash-backtrace.log"), text, "utf8");
      } catch (error) {
        lines.push(`INFO  could not write crash-backtrace.log: ${error.message}`);
      }
      const frames = text.split(/\r?\n/).filter((line) => /^#\d+\s/.test(line)).slice(0, 15);
      if (!frames.length) return [...lines, `INFO  ${debuggerPath} caught no frames of the early exit; its output is in crash-backtrace.log`];
      return [...lines, "INFO  backtrace of the early exit (crash-backtrace.log):", ...frames.map((frame) => `INFO    ${frame.trim()}`)];
    };
    const wrapUp = () => {
      driver.abort();
      stopping ??= Promise.all([driving, family ? family.stop() : null])
        .catch(() => {})
        .then(() => Promise.race([drained, waitTick(500)]))
        .then(() => {
          child.stdout.destroy();
          child.stderr.destroy();
          finish(report());
        });
      return stopping;
    };
    const overdue = () => {
      if (settled) return;
      text += `\n${debuggerPath} ran past its deadline and was stopped\n`;
      wrapUp();
    };
    const timer = typeof deadline === "number" ? setTimeout(overdue, deadline) : null;
    if (timer === null) deadline.then(overdue);
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      text += chunk;
    });
    child.stderr.on("data", (chunk) => {
      text += chunk;
    });
    child.on("error", (error) => {
      driver.abort();
      const lines = [error.code === "ENOENT" ? `INFO  no backtrace: ${error.path ?? command} is not installed` : `INFO  no backtrace: ${error.message}`];
      Promise.all([driving, family ? family.stop() : null])
        .catch(() => {})
        .then(() => finish(lines));
    });
    child.on("exit", () => {
      wrapUp();
    });
    if (drive && child.pid) driving = Promise.resolve().then(() => drive(driver.signal)).catch(() => {});
  });
}

export function statusReady(status) {
  return Boolean(status && status.started === true && typeof status.windows === "number" && status.windows >= 1);
}

export function tabLoaded(tab, url, hits) {
  return Boolean(tab && hits >= 1 && tab.url === url && tab.title === SMOKE_TITLE && tab.loading === false);
}

function waitTick(ms) {
  return new Promise((resolvePromise) => setTimeout(resolvePromise, ms));
}

export async function runSmoke(options) {
  mkdirSync(options.out, { recursive: true });
  const outRoot = resolve(options.out);
  const keptData = join(outRoot, "scratch-data");
  mkdirSync(keptData, { recursive: true });
  const dataDir = mkdtempSync(join(tmpdir(), "ardia-smoke-"));
  const results = [];
  let scratch = null;
  let server = null;
  let proc = null;
  let client = null;
  let stdoutText = "";
  let stderrText = "";
  let exitInfo = null;
  let launch = null;
  let family = null;
  let connected = false;
  let quitSent = false;
  let exited = null;
  const stdoutPath = join(outRoot, "stdout.log");
  const stderrPath = join(outRoot, "stderr.log");
  const summaryPath = join(outRoot, "smoke-gpui.md");
  const resultsPath = join(outRoot, "results.json");

  try {
    let layout;
    if (options.pkg) {
      scratch = mkdtempSync(join(tmpdir(), "ardia-gpui-smoke-"));
      layout = unpackPackage(options.pkg, scratch);
    } else {
      layout = resolveAppLayout(options.app);
    }
    const info = checkLayout(layout, { requireUbo: options.requireUbo });
    results.push(`PASS  layout verified (${layout.format}, libardia_app.so present, ubo=${info.hasUbo}, plugin_host=${info.hasPluginHost})`);

    if (options.layoutOnly) {
      return { ok: true, results };
    }

    seedSession(dataDir);
    server = await startSmokeServer();

    const env = { ...process.env, ARDIA_BACKGROUND: "1", ARDIA_DATA_DIR: dataDir, RUST_LOG: "info", XDG_SESSION_TYPE: "x11", [RUN_MARKER]: randomUUID() };
    delete env.WAYLAND_DISPLAY;
    const ardiaArgs = ["--no-onboarding", "--ozone-platform=x11"];
    if (options.noSandbox) ardiaArgs.push("--no-sandbox");

    const command = options.xvfb ? "xvfb-run" : layout.launcher;
    const args = options.xvfb
      ? ["-a", "-s", "-screen 0 1280x1024x24", layout.launcher, ...ardiaArgs]
      : ardiaArgs;

    launch = { launcher: layout.launcher, args: ardiaArgs, env, cwd: layout.runtime, xvfb: options.xvfb };
    proc = spawn(command, args, {
      cwd: layout.runtime,
      env,
      detached: true,
      stdio: ["ignore", "pipe", "pipe"],
    });
    family = proc.pid ? watchProcessFamily(proc.pid, { marker: env[RUN_MARKER] }) : null;
    exited = once(proc, "exit").catch(() => {});
    proc.stdout.setEncoding("utf8");
    proc.stderr.setEncoding("utf8");
    proc.stdout.on("data", (chunk) => {
      stdoutText += chunk;
    });
    proc.stderr.on("data", (chunk) => {
      stderrText += chunk;
    });
    proc.on("exit", (code, signal) => {
      exitInfo = { code, signal };
    });
    proc.on("error", (error) => {
      exitInfo = exitInfo ?? { code: null, signal: null, error };
    });

    const socketPath = join(dataDir, SOCKET_NAME);
    const socketDeadline = Date.now() + options.timeoutSeconds * 1000;
    let lastConnectError = "socket not created";
    while (Date.now() < socketDeadline) {
      if (exitInfo?.error) throw new Error(`Ardia could not be started with ${command}: ${exitInfo.error.message}`);
      if (exitInfo) {
        throw new Error(`Ardia exited early (code=${exitInfo.code}, signal=${exitInfo.signal}) before opening ${SOCKET_NAME}`);
      }
      if (existsSync(socketPath)) {
        try {
          client = await tryConnectUnix(socketPath);
          connected = true;
          break;
        } catch (error) {
          lastConnectError = error.message;
        }
      }
      await waitTick(200);
    }
    if (!client) {
      throw new Error(`Ardia did not expose a GPUI control socket within ${options.timeoutSeconds} s (${lastConnectError})`);
    }
    results.push(`PASS  GPUI libardia_app.so loaded and bound control socket (${SOCKET_NAME})`);

    const hello = await client.request(1, "hello", { protocol: CONTROL_PROTOCOL });
    if (hello.app !== "Ardia") throw new Error(`hello returned app='${hello.app}', expected Ardia`);
    if (hello.protocol !== CONTROL_PROTOCOL) throw new Error(`hello returned protocol=${hello.protocol}, expected ${CONTROL_PROTOCOL}`);
    if (options.expectedVersion && hello.version !== options.expectedVersion) {
      throw new Error(`hello returned version='${hello.version}', expected '${options.expectedVersion}'`);
    }
    results.push(`PASS  hello -> Ardia ${hello.version} (protocol ${hello.protocol})`);

    let status = null;
    const statusDeadline = Date.now() + 30_000;
    while (Date.now() < statusDeadline) {
      if (exitInfo) throw new Error(`Ardia exited early (code=${exitInfo.code}) while waiting for status`);
      status = await client.request(2, "status", {});
      if (statusReady(status)) break;
      await waitTick(250);
    }
    if (!statusReady(status)) {
      throw new Error(`status did not report a started window: ${JSON.stringify(status)}`);
    }
    results.push(`PASS  status -> started=${status.started}, windows=${status.windows}, engine=${status.engine}`);

    const opened = await client.request(3, "new_tab", { url: server.url });
    if (!opened || !opened.tab) throw new Error("new_tab returned no tab id");

    let loadedTab = null;
    let tabs = [];
    let reqId = 4;
    const loadDeadline = Date.now() + 30_000;
    while (Date.now() < loadDeadline) {
      if (exitInfo) throw new Error(`Ardia exited early (code=${exitInfo.code}) while waiting for ${server.url} to load`);
      tabs = await client.request(reqId, "list_tabs", {});
      reqId += 1;
      const tab = Array.isArray(tabs) ? tabs.find((item) => item.id === opened.tab) : null;
      if (tabLoaded(tab, server.url, server.hits())) {
        loadedTab = tab;
        break;
      }
      await waitTick(150);
    }
    if (!loadedTab) {
      const lastTab = Array.isArray(tabs) ? tabs.find((item) => item.id === opened.tab) : null;
      throw new Error(`tab ${opened.tab} did not finish loading ${server.url} (hits=${server.hits()}, tab=${JSON.stringify(lastTab)})`);
    }
    results.push(`PASS  new_tab + list_tabs -> loaded ${loadedTab.id} (${loadedTab.url}, title='${loadedTab.title}', hits=${server.hits()}, total tabs=${tabs.length})`);

    quitSent = true;
    const quit = await client.request(reqId, "quit", {});
    if (quit?.quitting !== true) throw new Error(`quit did not return quitting=true: ${JSON.stringify(quit)}`);
    client.close();
    client = null;
    const exitDeadline = Date.now() + 30_000;
    while (!exitInfo && Date.now() < exitDeadline) {
      await waitTick(200);
    }
    if (!exitInfo) throw new Error("Ardia did not exit within 30 s after quit");
    if (exitInfo.code !== 0) throw new Error(`Ardia exited with code ${exitInfo.code} (signal=${exitInfo.signal}) after quit`);
    results.push("PASS  quit -> exited cleanly with code 0");

    const launchLog = join(dataDir, "logs/launch.log");
    if (existsSync(launchLog)) {
      const text = readFileSync(launchLog, "utf8");
      if (/app start failed/i.test(text)) throw new Error("launch.log recorded an app start failure");
    }
    results.push("PASS  no app start failure in launch.log");
    return { ok: true, results };
  } catch (error) {
    results.push(`FAIL  ${error.message}`);
    if (quitSent && exited && !exitInfo) {
      await Promise.race([exited, new Promise((settle) => setTimeout(settle, 10_000).unref())]);
    }
    const afterQuit = launch && connected && quitSent && crashedBeforeSocket(exitInfo);
    const beforeSocket = launch && !connected && crashedBeforeSocket(exitInfo);
    if (afterQuit || beforeSocket) {
      if (client) client.close();
      client = null;
      if (family) await family.stop();
      family = null;
      rmSync(join(dataDir, SOCKET_NAME), { force: true });
      const retry = { ...launch, env: { ...launch.env, [RUN_MARKER]: randomUUID() } };
      if (afterQuit) {
        results.push("INFO  rerunning Ardia under the debugger to catch the crash after quit");
        const until = Date.now() + 240_000;
        results.push(...(await captureBacktrace(retry, options.debugger ?? "gdb", outRoot, 240_000, (signal) => quitOnceReady(dataDir, { signal, until }))));
      } else {
        results.push(...(await captureBacktrace(retry, options.debugger ?? "gdb", outRoot)));
      }
    }
    throw error;
  } finally {
    try {
      if (client) client.close();
      if (family) await family.stop();
      if (server) await server.close().catch(() => {});
      if (scratch) {
        try {
          rmSync(scratch, { recursive: true, force: true });
        } catch (error) {
          results.push(`INFO  could not remove the unpacked package: ${error.message}`);
        }
      }
      for (const kept of ["logs", "session.json"]) {
        if (!existsSync(join(dataDir, kept))) continue;
        try {
          cpSync(join(dataDir, kept), join(keptData, kept), { recursive: true });
        } catch (error) {
          results.push(`INFO  could not keep ${kept} from the scratch profile: ${error.message}`);
        }
      }
      writeFileSync(stdoutPath, stdoutText, "utf8");
      writeFileSync(stderrPath, stderrText, "utf8");
      const markdown = ["### Linux GPUI smoke", "```", ...results, "```", ""].join("\n");
      writeFileSync(summaryPath, markdown, "utf8");
      writeFileSync(resultsPath, JSON.stringify({ ok: !results.some((line) => line.startsWith("FAIL")), results }, null, 2) + "\n", "utf8");
      for (const line of results) console.log(line);
      const launchLog = join(dataDir, "logs/launch.log");
      if (existsSync(launchLog)) {
        const tail = readFileSync(launchLog, "utf8").split(/\r?\n/).slice(-60);
        if (tail.some(Boolean)) {
          console.log("--- launch.log ---");
          for (const line of tail) console.log(line);
        }
      }
      if (stderrText.trim()) {
        const tail = stderrText.split(/\r?\n/).slice(-60);
        console.log("--- stderr (tail) ---");
        for (const line of tail) console.log(line);
      }
    } finally {
      rmSync(dataDir, { recursive: true, force: true });
    }
  }
}

async function main() {
  let options;
  try {
    options = parseArgs(process.argv.slice(2));
  } catch (error) {
    console.error(`smoke-gpui.mjs: ${error.message}\n\n${USAGE}`);
    process.exit(64);
  }
  if (options.help) {
    console.log(USAGE);
    return;
  }
  try {
    await runSmoke(options);
  } catch (error) {
    console.error(`smoke-gpui.mjs: ${error.message}`);
    process.exit(1);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  await main();
}
