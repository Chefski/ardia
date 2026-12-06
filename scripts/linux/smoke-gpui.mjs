#!/usr/bin/env node
import { spawn, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { accessSync, chmodSync, closeSync, constants, cpSync, existsSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, readSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import http from "node:http";
import net from "node:net";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { deflateSync } from "node:zlib";

const USAGE = `usage: node scripts/linux/smoke-gpui.mjs (--app DIR | --package FILE) --out DIR [options]

Verifies a packaged Linux GPUI Ardia build end to end under Xvfb, or natively on a headless sway with --wayland:
  1. Checks the layout (the ardia browser binary, chrome in a raw build, libardia_app.so, optional Resources/Extensions/ublock, no retired ardia-ui).
  2. Launches Ardia with ARDIA_BACKGROUND=1 and a scratch ARDIA_DATA_DIR under xvfb-run.
  3. Connects to <data_dir>/ArdiaControl.sock and verifies:
     - hello (protocol 4, app Ardia, optional --expected-version)
     - status (started=true, windows>=1)
     - new_tab + list_tabs against a loopback HTTP server (title "Ardia GPUI Smoke", loading=false)
     - the page painted: at least 40000 pixels of its rgb(255,0,255) background on the X screen (without --wayland)
       (scripts/linux/screen_color.py reads the root window Ardia runs on)
     - with --wayland, the page on screen: grim finds the smoke page's colour pattern filling its viewport
       (wayland-page.png beside smoke-gpui.md), swaymsg clicks its field through the seat's cursor and the
       page counts exactly one click, wtype types into it through a virtual keyboard and the page sees the
       text exactly once, and the browser process maps only the packaged lib/ardia/libwayland-client.so.0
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
  --no-xvfb              run directly on the current DISPLAY instead of wrapping in xvfb-run; the paint check reads
                         its root window, so it needs a rootful X server (Xorg), not rootless XWayland
  --wayland              run on a headless sway (WLR_BACKENDS=headless, pixman) with no X display, letting
                         ardia-launch choose native Wayland; needs sway, swaymsg, grim and wtype
  --no-sandbox           pass --no-sandbox to Ardia
  --allow-unpainted      report a page that loaded but never reached the screen as WARN instead of FAIL, for an
                         engine that isn't this commit's own (Linux CI's nearest engine); a screen that can't be
                         read still fails
  --compositor           run on a compositing display (composited-start): reuse the compositing manager that owns
                         _NET_WM_CM_S<default screen> or start xcompmgr and wait for it, so Chromium sees a
                         compositing desktop as on GNOME, KDE and XWayland and hosted pages take the frame-hint path;
                         the launch fails if no compositor comes up or the one it started goes away
  -h, --help             show this help`;

export const SOCKET_NAME = "ArdiaControl.sock";
export const CONTROL_PROTOCOL = 4;
export const SMOKE_TITLE = "Ardia GPUI Smoke";
export const PAINT_MIN_PIXELS = 40_000;
export const SCREEN_COLOR = fileURLToPath(new URL("./screen_color.py", import.meta.url));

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
    wayland: false,
    noSandbox: false,
    compositor: false,
    allowUnpainted: false,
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
    else if (flag === "--wayland") options.wayland = true;
    else if (flag === "--no-sandbox") options.noSandbox = true;
    else if (flag === "--compositor") options.compositor = true;
    else if (flag === "--allow-unpainted") options.allowUnpainted = true;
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

export const PACKAGED_BROWSER = "ardia";
export const BUILT_BROWSER = "chrome";
export const HAND_OFF_MARKER = "Ardia hand-off: ";
export const PROFILE_IN_USE_EXIT = 21;
export const PROFILE_IN_USE_LINE = /Ardia hand-off: Another Ardia (\(pid \d+\) )?is using the profile in /;

function fileStartsWith(path, text) {
  const wanted = Buffer.from(text, "latin1");
  const head = Buffer.alloc(wanted.length);
  const fd = openSync(path, "r");
  try {
    return readSync(fd, head, 0, head.length, 0) === head.length && head.equals(wanted);
  } finally {
    closeSync(fd);
  }
}

export function engineHandsOff(binary) {
  return spawnSync("grep", ["-aqsF", HAND_OFF_MARKER, binary]).status === 0;
}

function browserIn(runtime) {
  for (const name of [PACKAGED_BROWSER, BUILT_BROWSER]) {
    const path = join(runtime, name);
    if (existsSync(path) && statSync(path).isFile()) return path;
  }
  return null;
}

export function resolveAppLayout(appDir) {
  if (!existsSync(appDir) || !statSync(appDir).isDirectory()) throw new Error(`no app directory at ${appDir}`);
  const systemRuntime = join(appDir, "usr/lib/ardia");
  const systemBrowser = browserIn(systemRuntime);
  if (systemBrowser) {
    const launcher = existsSync(join(systemRuntime, "ardia-launch")) ? join(systemRuntime, "ardia-launch") : systemBrowser;
    return { format: "dir", root: appDir, runtime: systemRuntime, launcher };
  }
  const nestedRuntime = join(appDir, "lib/ardia");
  const nestedBrowser = browserIn(nestedRuntime);
  if (nestedBrowser) {
    const launcher = existsSync(join(appDir, "bin/ardia"))
      ? join(appDir, "bin/ardia")
      : existsSync(join(nestedRuntime, "ardia-launch"))
        ? join(nestedRuntime, "ardia-launch")
        : nestedBrowser;
    return { format: "dir", root: appDir, runtime: nestedRuntime, launcher };
  }
  if (existsSync(join(appDir, BUILT_BROWSER))) {
    const launcher = existsSync(join(appDir, "ardia-launch")) ? join(appDir, "ardia-launch") : join(appDir, BUILT_BROWSER);
    return { format: "dir", root: appDir, runtime: appDir, launcher };
  }
  throw new Error(`'${appDir}' has no chrome, lib/ardia/ardia or usr/lib/ardia/ardia`);
}

export function checkLayout(layout, { requireUbo = false } = {}) {
  const found = layout.format === "dir" ? browserIn(layout.runtime) : null;
  const browserName = found ? basename(found) : PACKAGED_BROWSER;
  const chrome = join(layout.runtime, browserName);
  const appLib = join(layout.runtime, "libardia_app.so");
  const legacyUi = join(layout.runtime, "ardia-ui");
  for (const [path, name] of [[chrome, browserName], [appLib, "libardia_app.so"]]) {
    if (!existsSync(path)) throw new Error(`'${layout.runtime}' has no ${name}`);
    if (!statSync(path).isFile()) throw new Error(`'${layout.runtime}' has ${name}, but it is not a file`);
  }
  if (existsSync(legacyUi)) throw new Error(`'${layout.runtime}' still contains retired ardia-ui`);
  if (layout.format === "tar.xz" && !existsSync(join(layout.root, "install.sh"))) {
    throw new Error(`'${layout.root}' has no install.sh`);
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
    const relaunch = join(layout.runtime, BUILT_BROWSER);
    if (!existsSync(relaunch) || !statSync(relaunch).isFile()) {
      throw new Error(`the ${layout.format} package has no ${relaunch}, the path a browser from before the rename relaunches through`);
    }
    try {
      accessSync(relaunch, constants.X_OK);
    } catch {
      throw new Error(`the ${layout.format} package's ${relaunch} is not executable`);
    }
    if (!fileStartsWith(relaunch, `#!/bin/sh\nexec `)) {
      throw new Error(`the ${layout.format} package's ${relaunch} is not the script that runs ${PACKAGED_BROWSER}`);
    }
  }
  const handsOff = engineHandsOff(chrome);
  if (layout.format !== "dir" && !handsOff) {
    throw new Error(`the ${layout.format} package's engine has no second-launch hand-off ('${HAND_OFF_MARKER.trim()}'), which a browser named ${PACKAGED_BROWSER} needs: Chromium's singleton only recognises a running browser named chrome`);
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
    handsOff,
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

export function tryConnectUnix(socketPath) {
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

export const PAGE_COLOR = [255, 0, 255];
export const FIELD_COLOR = [255, 255, 0];
export const FIELD_BOX = { x: 40, y: 40, width: 400, height: 80 };
export const TYPED_TEXT = "ardiawayland42";

const css = ([r, g, b]) => `rgb(${r}, ${g}, ${b})`;

export const SMOKE_PAGE = `<!doctype html><html><head><title>${SMOKE_TITLE}</title><style>
html, body { margin: 0; width: 100%; height: 100%; overflow: hidden; background: ${css(PAGE_COLOR)}; }
#field { position: fixed; left: ${FIELD_BOX.x}px; top: ${FIELD_BOX.y}px; width: ${FIELD_BOX.width}px; height: ${FIELD_BOX.height}px; box-sizing: border-box; margin: 0; padding: 0; border: 0; outline: none; background: ${css(FIELD_COLOR)}; color: ${css(FIELD_COLOR)}; caret-color: transparent; font-size: 32px; }
</style></head><body><input id="field" autocomplete="off" spellcheck="false"><script>
let seq = 0;
let clicks = 0;
const field = document.getElementById("field");
const report = (params) => fetch("/event?" + new URLSearchParams({ ...params, seq: String(seq++) }), { cache: "no-store" }).catch(() => {});
document.addEventListener("click", () => report({ type: "click", count: String(++clicks) }));
field.addEventListener("focus", () => report({ type: "focus" }));
field.addEventListener("input", () => report({ type: "input", value: field.value }));
addEventListener("load", () => requestAnimationFrame(() => requestAnimationFrame(() => report({ type: "ready", width: String(innerWidth), height: String(innerHeight), scale: String(devicePixelRatio) }))));
</script></body></html>`;

function startSmokeServer() {
  let smokeHits = 0;
  const events = [];
  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    if (url.pathname === "/event") {
      const event = Object.fromEntries(url.searchParams);
      event.seq = Number(event.seq ?? events.length);
      events.push(event);
      res.writeHead(204, { "Cache-Control": "no-store" });
      res.end();
      return;
    }
    if (url.pathname === "/smoke") smokeHits += 1;
    const body = Buffer.from(SMOKE_PAGE, "utf8");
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
        events: (type) => events.filter((event) => event.type === type).sort((a, b) => a.seq - b.seq),
        close: () =>
          new Promise((done) => {
            server.close(() => done());
            server.closeAllConnections();
          }),
      });
    });
  });
}

export const COMPOSITED_START = fileURLToPath(new URL("./composited-start", import.meta.url));

export function launchCommand({ launcher, args, xvfb, compositor }) {
  const target = compositor ? [COMPOSITED_START, launcher, ...args] : [launcher, ...args];
  return xvfb ? ["xvfb-run", [...XVFB_ARGS, ...target]] : [target[0], target.slice(1)];
}

export function backtraceCommand({ debuggerPath, launcher, args, xvfb, compositor }) {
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
  return launchCommand({ launcher: debuggerPath, args: gdbArgs, xvfb, compositor });
}

export const XVFB_ARGS = ["-a", "-s", "-screen 0 1280x1024x24"];
export const SHARED_WAYLAND_LIBRARY = "libwayland-client.so.0";

export function displayLaunch({ xvfb = true, wayland = null, noSandbox = false, compositor = false }, launcher, baseEnv) {
  const env = { ...baseEnv };
  const ardiaArgs = ["--no-onboarding"];
  delete env.WAYLAND_SOCKET;
  if (wayland) {
    env.WAYLAND_DISPLAY = wayland.name;
    env.XDG_RUNTIME_DIR = wayland.runtimeDir;
    env.XDG_SESSION_TYPE = "wayland";
    delete env.DISPLAY;
    delete env.ARDIA_OZONE_PLATFORM;
  } else {
    env.XDG_SESSION_TYPE = "x11";
    delete env.WAYLAND_DISPLAY;
    ardiaArgs.push("--ozone-platform=x11");
  }
  if (noSandbox) ardiaArgs.push("--no-sandbox");
  const underXvfb = xvfb && !wayland;
  const composited = compositor && !wayland;
  const [command, args] = wayland ? [launcher, ardiaArgs] : launchCommand({ launcher, args: ardiaArgs, xvfb: underXvfb, compositor: composited });
  return { command, args, ardiaArgs, env, xvfb: underXvfb, compositor: composited };
}

export const SWAY_OUTPUT = { width: 1280, height: 1024 };
const COMPOSITOR_VARIABLES = ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET", "SWAYSOCK", "I3SOCK"];

export function swayConfig({ width, height } = SWAY_OUTPUT) {
  return [`output * mode ${width}x${height} position 0 0 scale 1`, "xwayland disable", "default_border none", "default_floating_border none", "focus_follows_mouse no", ""].join("\n");
}

export function swayEnv(runtimeDir, base = process.env) {
  const env = { ...base, XDG_RUNTIME_DIR: runtimeDir, WLR_BACKENDS: "headless", WLR_HEADLESS_OUTPUTS: "1", WLR_LIBINPUT_NO_DEVICES: "1", WLR_RENDERER: "pixman" };
  for (const name of COMPOSITOR_VARIABLES) delete env[name];
  return env;
}

export function clientEnv(sway, base = process.env) {
  const env = { ...base, XDG_RUNTIME_DIR: sway.runtimeDir, WAYLAND_DISPLAY: sway.name, SWAYSOCK: sway.ipc };
  delete env.DISPLAY;
  delete env.WAYLAND_SOCKET;
  return env;
}

function runTool(command, args, env, what, timeout = 30_000) {
  return new Promise((resolvePromise, rejectPromise) => {
    let stdout = "";
    let stderr = "";
    const child = spawn(command, args, { env, stdio: ["ignore", "pipe", "pipe"] });
    const timer = setTimeout(() => child.kill("SIGKILL"), timeout);
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    child.on("error", (error) => {
      clearTimeout(timer);
      rejectPromise(new Error(`${what}: ${command} could not run (${error.code ?? error.message})`));
    });
    child.on("close", (code, signal) => {
      clearTimeout(timer);
      if (code === 0) return resolvePromise(stdout);
      const said = stderr.trim() ? `: ${stderr.trim().split(/\r?\n/).slice(-3).join(" | ")}` : "";
      rejectPromise(new Error(`${what}: ${command} ${args.join(" ")} ${signal ? `was stopped by ${signal} after ${timeout} ms` : `exited ${code}`}${said}`));
    });
  });
}

export function swayOutput(text) {
  let outputs;
  try {
    outputs = JSON.parse(text);
  } catch {
    return null;
  }
  const active = Array.isArray(outputs) ? outputs.filter((output) => output && output.active !== false && output.rect) : [];
  if (active.length !== 1) return null;
  const { x, y, width, height } = active[0].rect;
  return [x, y, width, height].every(Number.isInteger) ? { name: active[0].name, x, y, width, height, scale: active[0].scale ?? 1 } : null;
}

export async function startSway(runtimeDir, { command = "sway", swaymsg = "swaymsg", timeoutMs = 15_000, output = SWAY_OUTPUT } = {}) {
  mkdirSync(runtimeDir, { recursive: true, mode: 0o700 });
  chmodSync(runtimeDir, 0o700);
  const config = join(runtimeDir, "sway.config");
  writeFileSync(config, swayConfig(output), "utf8");
  let log = "";
  let exitInfo = null;
  const proc = spawn(command, ["-c", config], { env: swayEnv(runtimeDir), detached: true, stdio: ["ignore", "pipe", "pipe"] });
  const exited = once(proc, "exit").catch(() => {});
  proc.stdout.setEncoding("utf8");
  proc.stderr.setEncoding("utf8");
  proc.stdout.on("data", (chunk) => {
    log += chunk;
  });
  proc.stderr.on("data", (chunk) => {
    log += chunk;
  });
  proc.on("exit", (code, signal) => {
    exitInfo = { code, signal };
  });
  proc.on("error", (error) => {
    exitInfo = exitInfo ?? { code: null, signal: null, error };
  });
  const stop = async () => {
    if (exitInfo || !proc.pid) return;
    for (const signal of ["SIGTERM", "SIGKILL"]) {
      try {
        process.kill(-proc.pid, signal);
      } catch {
        return;
      }
      await Promise.race([exited, new Promise((settle) => setTimeout(settle, 5_000).unref())]);
      if (exitInfo) return;
    }
  };
  const tail = () => log.trim().split(/\r?\n/).slice(-5).join(" | ");
  const said = () => (tail() ? `: ${tail()}` : "");
  const deadline = Date.now() + timeoutMs;
  let lastOutput = "no output yet";
  while (Date.now() < deadline) {
    if (exitInfo) {
      const why = exitInfo.error ? exitInfo.error.message : `code=${exitInfo.code}, signal=${exitInfo.signal}`;
      throw new Error(`sway exited before serving a Wayland display (${why})${said()}`);
    }
    let entries = [];
    try {
      entries = readdirSync(runtimeDir);
    } catch {}
    const name = entries.find((entry) => /^wayland-\d+$/.test(entry));
    const ipc = entries.find((entry) => /^sway-ipc\..+\.sock$/.test(entry));
    if (name && ipc) {
      const sway = { name, runtimeDir, ipc: join(runtimeDir, ipc), stop, log: () => log };
      let found = null;
      try {
        const listed = await runTool(swaymsg, ["-s", sway.ipc, "-t", "get_outputs", "-r"], clientEnv(sway), "swaymsg", 5_000);
        found = swayOutput(listed);
        lastOutput = found ? `${found.width}x${found.height}` : `swaymsg listed no single active output: ${listed.trim().slice(0, 200)}`;
      } catch (error) {
        lastOutput = error.message.slice(0, 300);
      }
      if (found && found.width === output.width && found.height === output.height) return { ...sway, output: found };
    }
    await waitTick(100);
  }
  await stop();
  throw new Error(`sway did not serve a ${output.width}x${output.height} Wayland output within ${timeoutMs} ms (${lastOutput})${said()}`);
}

function encodeWaylandArgs(args) {
  return Buffer.concat(
    args.map((arg) => {
      if (typeof arg === "string") {
        const bytes = Buffer.from(`${arg}\0`, "utf8");
        const padded = Buffer.alloc(4 + Math.ceil(bytes.length / 4) * 4);
        padded.writeUInt32LE(bytes.length, 0);
        bytes.copy(padded, 4);
        return padded;
      }
      const word = Buffer.alloc(4);
      word.writeUInt32LE(arg >>> 0, 0);
      return word;
    }),
  );
}

function readWaylandString(body, at) {
  const length = body.readUInt32LE(at);
  return { text: length ? body.toString("utf8", at + 4, at + 4 + length - 1) : null, next: at + 4 + Math.ceil(length / 4) * 4 };
}

class WaylandWire {
  constructor(socket) {
    this.socket = socket;
    this.nextId = 2;
    this.handlers = new Map();
    this.pending = Buffer.alloc(0);
    this.failure = null;
    this.wake = null;
    this.globals = new Map();
    this.handlers.set(1, (opcode, body) => {
      if (opcode === 0) this.fail(new Error(`the compositor sent error ${body.readUInt32LE(4)} on object ${body.readUInt32LE(0)}: ${readWaylandString(body, 8).text}`));
    });
    socket.on("data", (data) => this.receive(data));
    socket.on("error", (error) => this.fail(error));
    socket.on("close", () => this.fail(new Error("the compositor closed the Wayland connection")));
  }

  fail(error) {
    this.failure ??= error;
    this.wake?.();
  }

  newId(handler = () => {}) {
    const id = this.nextId++;
    this.handlers.set(id, handler);
    return id;
  }

  send(objectId, opcode, args = []) {
    const body = encodeWaylandArgs(args);
    const header = Buffer.alloc(8);
    header.writeUInt32LE(objectId, 0);
    header.writeUInt32LE((((8 + body.length) << 16) | opcode) >>> 0, 4);
    this.socket.write(Buffer.concat([header, body]));
  }

  receive(data) {
    this.pending = Buffer.concat([this.pending, data]);
    while (this.pending.length >= 8) {
      const size = this.pending.readUInt32LE(4) >>> 16;
      if (size < 8) {
        this.fail(new Error(`the compositor sent a ${size}-byte Wayland message`));
        this.pending = Buffer.alloc(0);
        break;
      }
      if (this.pending.length < size) break;
      const objectId = this.pending.readUInt32LE(0);
      const opcode = this.pending.readUInt32LE(4) & 0xffff;
      const body = this.pending.subarray(8, size);
      this.pending = this.pending.subarray(size);
      try {
        this.handlers.get(objectId)?.(opcode, body);
      } catch (error) {
        this.fail(new Error(`a malformed Wayland message for object ${objectId}: ${error.message}`));
      }
    }
    this.wake?.();
  }

  async until(test, timeoutMs, what) {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      if (this.failure) throw this.failure;
      if (test()) return;
      const left = deadline - Date.now();
      if (left <= 0) throw new Error(`timed out waiting for ${what}`);
      await new Promise((done) => {
        const timer = setTimeout(done, Math.min(left, 250));
        this.wake = () => {
          clearTimeout(timer);
          done();
        };
      });
      this.wake = null;
    }
  }

  async roundtrip(timeoutMs) {
    let done = false;
    const callback = this.newId(() => {
      done = true;
    });
    this.send(1, 0, [callback]);
    await this.until(() => done, timeoutMs, "a Wayland roundtrip");
    this.handlers.delete(callback);
  }

  bind(registry, name, version) {
    const global = this.globals.get(name);
    if (!global) throw new Error(`the compositor offers no ${name}`);
    const id = this.newId();
    this.send(registry, 0, [global.name, name, Math.min(version, global.version), id]);
    return id;
  }
}

export const VIRTUAL_POINTER_MANAGER = "zwlr_virtual_pointer_manager_v1";

export async function holdVirtualPointer(sway, { timeoutMs = 10_000 } = {}) {
  const socket = await new Promise((done, fail) => {
    const connection = net.createConnection(join(sway.runtimeDir, sway.name));
    const timer = setTimeout(() => {
      connection.destroy();
      fail(new Error(`could not give the seat a pointer: no connection to ${sway.name} within ${timeoutMs} ms`));
    }, timeoutMs);
    timer.unref();
    connection.once("connect", () => {
      clearTimeout(timer);
      connection.removeListener("error", fail);
      done(connection);
    });
    connection.once("error", (error) => {
      clearTimeout(timer);
      fail(error);
    });
  });
  const wire = new WaylandWire(socket);
  try {
    const registry = wire.newId((opcode, body) => {
      if (opcode !== 0) return;
      const { text, next } = readWaylandString(body, 4);
      if (!wire.globals.has(text)) wire.globals.set(text, { name: body.readUInt32LE(0), version: body.readUInt32LE(next) });
    });
    wire.send(1, 1, [registry]);
    await wire.roundtrip(timeoutMs);
    const seat = wire.bind(registry, "wl_seat", 1);
    const manager = wire.bind(registry, VIRTUAL_POINTER_MANAGER, 1);
    const pointer = wire.newId();
    wire.send(manager, 0, [seat, pointer]);
    await wire.roundtrip(timeoutMs);
    return {
      close() {
        if (!socket.destroyed && !wire.failure) wire.send(pointer, 8);
        socket.end();
        socket.destroy();
      },
    };
  } catch (error) {
    socket.destroy();
    throw new Error(`could not give the seat a pointer: ${error.message}`);
  }
}

export function parsePpm(data) {
  const fields = [];
  let at = 0;
  while (fields.length < 4) {
    while (at < data.length && /\s/.test(String.fromCharCode(data[at]))) at += 1;
    if (data[at] === 0x23) {
      while (at < data.length && data[at] !== 0x0a) at += 1;
      continue;
    }
    const start = at;
    while (at < data.length && !/\s/.test(String.fromCharCode(data[at]))) at += 1;
    if (start === at) throw new Error("the PPM header ends early");
    fields.push(data.toString("latin1", start, at));
  }
  const [magic, width, height, max] = [fields[0], Number(fields[1]), Number(fields[2]), Number(fields[3])];
  if (magic !== "P6" || !Number.isInteger(width) || !Number.isInteger(height) || width <= 0 || height <= 0 || max !== 255) {
    throw new Error(`not an 8-bit binary PPM (${fields.join(" ")})`);
  }
  const pixels = data.subarray(at + 1, at + 1 + width * height * 3);
  if (pixels.length !== width * height * 3) throw new Error(`the PPM holds ${pixels.length} bytes of pixels, not ${width * height * 3}`);
  return { width, height, pixels };
}

const CRC_TABLE = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});

function crc32(buffer) {
  let c = 0xffffffff;
  for (const byte of buffer) c = CRC_TABLE[(c ^ byte) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length, 0);
  const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body), 0);
  return Buffer.concat([length, body, crc]);
}

export function encodePng({ width, height, pixels }) {
  const stride = width * 3;
  const raw = Buffer.alloc((stride + 1) * height);
  for (let row = 0; row < height; row += 1) pixels.copy(raw, row * (stride + 1) + 1, row * stride, (row + 1) * stride);
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header.set([8, 2, 0, 0, 0], 8);
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), pngChunk("IHDR", header), pngChunk("IDAT", deflateSync(raw)), pngChunk("IEND", Buffer.alloc(0))]);
}

function colourBox({ width, height, pixels }, [r, g, b], tolerance = 8) {
  let count = 0;
  let left = width;
  let top = height;
  let right = -1;
  let bottom = -1;
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const at = (y * width + x) * 3;
      if (Math.abs(pixels[at] - r) > tolerance || Math.abs(pixels[at + 1] - g) > tolerance || Math.abs(pixels[at + 2] - b) > tolerance) continue;
      count += 1;
      if (x < left) left = x;
      if (x > right) right = x;
      if (y < top) top = y;
      if (y > bottom) bottom = y;
    }
  }
  return count ? { count, x: left, y: top, width: right - left + 1, height: bottom - top + 1 } : { count: 0 };
}

export function findPage(image, viewport) {
  const scale = viewport.scale > 0 ? viewport.scale : 1;
  const want = { width: Math.round(viewport.width * scale), height: Math.round(viewport.height * scale) };
  const page = colourBox(image, PAGE_COLOR);
  const field = colourBox(image, FIELD_COLOR);
  const fail = (why) => ({ ok: false, why, page, field });
  if (!page.count) return fail(`the ${image.width}x${image.height} output shows none of the page's colour, so the page frame is blank`);
  const close = (a, b) => Math.abs(a - b) <= 2;
  if (!close(page.width, want.width) || !close(page.height, want.height)) {
    return fail(`the page's colour spans ${page.width}x${page.height} at (${page.x},${page.y}), not the ${want.width}x${want.height} viewport the page reported`);
  }
  const solid = (page.count + field.count) / (page.width * page.height);
  if (solid < 0.98) return fail(`the page's colour covers only ${(solid * 100).toFixed(1)}% of its ${page.width}x${page.height} viewport at (${page.x},${page.y})`);
  const expected = { x: page.x + Math.round(FIELD_BOX.x * scale), y: page.y + Math.round(FIELD_BOX.y * scale), width: Math.round(FIELD_BOX.width * scale), height: Math.round(FIELD_BOX.height * scale) };
  if (!field.count || !["x", "y", "width", "height"].every((key) => close(field[key], expected[key]))) {
    const seen = field.count ? `${field.width}x${field.height} at (${field.x},${field.y})` : "nowhere";
    return fail(`the page's field is ${seen}, not ${expected.width}x${expected.height} at (${expected.x},${expected.y})`);
  }
  return { ok: true, page, field, solid };
}

export function libwaylandPaths(maps) {
  const paths = new Set();
  for (const line of maps.split("\n")) {
    const match = /^\S+\s+\S+\s+\S+\s+\S+\s+\d+\s+(\/.*)$/.exec(line);
    if (!match) continue;
    const path = match[1].replace(/ \(deleted\)$/, "");
    if (/^libwayland-client\.so(\.|$)/.test(basename(path))) paths.add(path);
  }
  return [...paths];
}

function readProc(procRoot, pid, name, resolveLink = false) {
  try {
    return resolveLink ? realpathSync(join(procRoot, String(pid), name)) : readFileSync(join(procRoot, String(pid), name), "utf8");
  } catch {
    return null;
  }
}

export function checkWaylandMappings({ pids, procRoot = "/proc", chrome, library }) {
  const chromePath = realpathSync(chrome);
  const libraryPath = realpathSync(library);
  const rows = [];
  for (const pid of [...new Set(pids)].sort((a, b) => a - b)) {
    const maps = readProc(procRoot, pid, "maps");
    if (maps === null) continue;
    const exe = readProc(procRoot, pid, "exe", true);
    const cmdline = readProc(procRoot, pid, "cmdline") ?? "";
    rows.push({ pid, chrome: exe === chromePath, browser: exe === chromePath && !/(^|[\s\0])--type=/.test(cmdline), mapped: libwaylandPaths(maps) });
  }
  const browsers = rows.filter((row) => row.browser);
  if (browsers.length !== 1) throw new Error(`/proc shows ${browsers.length} browser processes running ${chromePath} among ${rows.length} readable Ardia processes, not 1`);
  const [browser] = browsers;
  if (browser.mapped.length !== 1 || browser.mapped[0] !== libraryPath) {
    throw new Error(`the browser process ${browser.pid} maps ${browser.mapped.length ? browser.mapped.join(", ") : "no libwayland-client"}, not only the packaged ${libraryPath}`);
  }
  const strays = rows.filter((row) => row.chrome && row.mapped.some((path) => path !== libraryPath));
  if (strays.length) throw new Error(`chrome process ${strays[0].pid} maps ${strays[0].mapped.join(", ")}, not only the packaged ${libraryPath}`);
  return { browser, mapping: rows.filter((row) => row.mapped.length) };
}

async function waitUntil(test, timeoutMs, what, exited) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const found = test();
    if (found) return found;
    const exit = exited();
    if (exit) throw new Error(`Ardia exited early (code=${exit.code}, signal=${exit.signal}) while waiting for ${what}`);
    if (Date.now() >= deadline) throw new Error(`timed out after ${timeoutMs} ms waiting for ${what}`);
    await waitTick(100);
  }
}

export async function verifyWaylandPage({ sway, server, outRoot, runtime, pids, exited, results, tools = {} }) {
  const env = clientEnv(sway);
  const swaymsg = (...args) => runTool(tools.swaymsg ?? "swaymsg", ["-s", sway.ipc, ...args], env, "swaymsg");
  const ready = await waitUntil(() => server.events("ready")[0], 20_000, "the smoke page to report its layout", exited);
  const viewport = { width: Number(ready.width), height: Number(ready.height), scale: Number(ready.scale) || 1 };
  const capture = join(sway.runtimeDir, "frame.ppm");
  let image = null;
  let frame = { ok: false, why: "grim took no frame" };
  const frameDeadline = Date.now() + (tools.frameTimeoutMs ?? 20_000);
  while (Date.now() < frameDeadline) {
    rmSync(capture, { force: true });
    await runTool(tools.grim ?? "grim", ["-t", "ppm", capture], env, "grim");
    image = parsePpm(readFileSync(capture));
    frame = findPage(image, viewport);
    if (frame.ok) break;
    await waitTick(250);
  }
  if (image) writeFileSync(join(outRoot, "wayland-page.png"), encodePng(image));
  if (!frame.ok) throw new Error(`grim: ${frame.why} (wayland-page.png)`);
  const { page, field } = frame;
  results.push(`PASS  grim: the page's colour pattern fills its ${page.width}x${page.height} viewport at (${page.x},${page.y}) on the ${image.width}x${image.height} output, ${(frame.solid * 100).toFixed(1)}% solid (wayland-page.png)`);

  const pointer = await holdVirtualPointer(sway);
  try {
    const x = field.x + Math.floor(field.width / 2);
    const y = field.y + Math.floor(field.height / 2);
    await swaymsg("seat", "-", "cursor", "set", String(x), String(y));
    await waitTick(150);
    await swaymsg("seat", "-", "cursor", "press", "button1");
    await waitTick(50);
    await swaymsg("seat", "-", "cursor", "release", "button1");
    await waitUntil(() => server.events("click").length > 0, 10_000, "the page to count a click", exited);
    await waitTick(500);
    const clicks = server.events("click").length;
    if (clicks !== 1) throw new Error(`pointer: one swaymsg click at (${x},${y}) reached the page ${clicks} times`);
    results.push(`PASS  pointer: swaymsg clicked the page's field at (${x},${y}) through the seat's cursor and the page counted exactly 1 click`);

    await runTool(tools.wtype ?? "wtype", ["-s", "1000", "-d", "30", TYPED_TEXT], env, "wtype", 60_000);
    const typed = () => server.events("input").at(-1)?.value;
    await waitUntil(() => typed() === TYPED_TEXT || (typed() ?? "").length > TYPED_TEXT.length, 15_000, `the page to see '${TYPED_TEXT}' typed`, exited).catch((error) => {
      throw new Error(`keyboard: ${error.message} (it holds '${typed() ?? ""}')`);
    });
    await waitTick(500);
    const inputs = server.events("input");
    if (typed() !== TYPED_TEXT) throw new Error(`keyboard: wtype typed '${TYPED_TEXT}' once, but the field holds '${typed()}'`);
    if (inputs.length !== TYPED_TEXT.length) throw new Error(`keyboard: wtype typed ${TYPED_TEXT.length} characters, but the page saw ${inputs.length} input events`);
    results.push(`PASS  keyboard: wtype typed '${TYPED_TEXT}' through a virtual keyboard and the focused field holds it exactly once (${inputs.length} input events)`);
    await waitTick(500);
    const settledClicks = server.events("click").length;
    if (settledClicks !== 1) throw new Error(`pointer: one swaymsg click at (${x},${y}) reached the page ${settledClicks} times by the end of the keyboard stage`);
    results.push(`PASS  pointer: the page still counts exactly 1 click after the keyboard stage settled`);
  } finally {
    pointer.close();
  }

  const library = join(runtime, SHARED_WAYLAND_LIBRARY);
  const { browser, mapping } = checkWaylandMappings({ pids: pids(), procRoot: tools.procRoot ?? "/proc", chrome: browserIn(runtime) ?? join(runtime, BUILT_BROWSER), library });
  results.push(`PASS  /proc maps: the browser process ${browser.pid} maps only the packaged ${SHARED_WAYLAND_LIBRARY} (${mapping.length} Ardia processes map a libwayland-client, all chrome ones this copy)`);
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
    pids() {
      note();
      return livingMembers().map((row) => row.pid);
    },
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
  const [command, args] = backtraceCommand({ debuggerPath, launcher: launch.launcher, args: launch.args, xvfb: launch.xvfb, compositor: launch.compositor });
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

function runLaunch(command, args, cwd, env, timeoutMs) {
  return new Promise((resolveLaunch) => {
    const child = spawn(command, args, { cwd, env, stdio: ["ignore", "pipe", "pipe"] });
    let output = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => { output += chunk; });
    child.stderr.on("data", (chunk) => { output += chunk; });
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      output += `\n(killed after ${timeoutMs / 1000} s)`;
    }, timeoutMs);
    child.on("error", (error) => {
      clearTimeout(timer);
      resolveLaunch({ code: null, signal: null, output: `${output}${error.message}` });
    });
    child.on("close", (code, signal) => {
      clearTimeout(timer);
      resolveLaunch({ code, signal, output });
    });
  });
}

function waitTick(ms) {
  return new Promise((resolvePromise) => setTimeout(resolvePromise, ms));
}

export function xDisplayOf(environs, inherited = {}) {
  const candidates = [];
  for (const environ of environs) {
    const vars = new Map();
    for (const entry of environ.split("\0")) {
      const at = entry.indexOf("=");
      if (at > 0) vars.set(entry.slice(0, at), entry.slice(at + 1));
    }
    const display = vars.get("DISPLAY");
    if (display) candidates.push({ DISPLAY: display, XAUTHORITY: vars.get("XAUTHORITY") ?? "" });
  }
  const movedDisplay = candidates.find((found) => found.DISPLAY !== inherited.DISPLAY);
  const movedAuthorityOnly = candidates.find((found) => found.XAUTHORITY !== (inherited.XAUTHORITY ?? ""));
  return movedDisplay ?? movedAuthorityOnly ?? null;
}

function markedEnvirons(marker) {
  const environs = [];
  for (const pid of markedPids(marker)) {
    try {
      environs.push(readFileSync(`/proc/${pid}/environ`, "latin1"));
    } catch {}
  }
  return environs;
}

export function sampleScreenWithX11(display) {
  if (!display?.DISPLAY) throw new Error("no X display found for Ardia");
  const env = { ...process.env, DISPLAY: display.DISPLAY };
  if (display.XAUTHORITY) env.XAUTHORITY = display.XAUTHORITY;
  const res = spawnSync("python3", ["-I", SCREEN_COLOR, "--display", display.DISPLAY, "--rgb", PAGE_COLOR.join(",")], { encoding: "utf8", env, timeout: 20_000 });
  if (res.error) throw res.error;
  if (res.status !== 0) throw new Error((res.stderr || `screen_color.py exited ${res.status}`).trim());
  return JSON.parse(res.stdout);
}

export async function waitForPaint(display, sample, deadline) {
  let last = null;
  let lastError = null;
  for (;;) {
    try {
      last = await sample(display);
      lastError = null;
      if (last.matched >= PAINT_MIN_PIXELS) return { painted: true, sample: last, error: null };
    } catch (error) {
      lastError = error;
    }
    if (Date.now() >= deadline) return { painted: false, sample: last, error: last ? null : lastError };
    await waitTick(500);
  }
}

export function paintVerdict(paint, allowUnpainted) {
  if (paint.error) {
    throw new Error(`could not read the X screen to check the page painted: ${paint.error.message} (screen_color.py reads the root window of a rootful X server such as Xvfb or Xorg, not rootless XWayland)`);
  }
  const seen = `${paint.sample.matched} px of rgb(${PAGE_COLOR.join(",")}) on the ${paint.sample.width}x${paint.sample.height} screen`;
  if (paint.painted) return `PASS  page painted -> ${seen}`;
  const missing = `the loaded page never reached the screen: ${seen}, need ${PAINT_MIN_PIXELS}`;
  if (allowUnpainted) return `WARN  ${missing} (allowed by --allow-unpainted)`;
  throw new Error(missing);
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
  let sway = null;
  let swayRuntime = null;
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

    if (options.wayland) {
      if (!existsSync(join(layout.runtime, SHARED_WAYLAND_LIBRARY))) {
        throw new Error(`'${layout.runtime}' has no ${SHARED_WAYLAND_LIBRARY}, so this engine can't run pages natively on Wayland`);
      }
      swayRuntime = mkdtempSync(join(tmpdir(), "ardia-sway-"));
      sway = await startSway(swayRuntime, { command: options.sway ?? "sway", swaymsg: options.swaymsg ?? "swaymsg" });
      results.push(`PASS  headless sway serving ${sway.name} on a ${sway.output.width}x${sway.output.height} output (${sway.output.name ?? "headless"}), with no X display`);
    }

    seedSession(dataDir);
    server = await startSmokeServer();

    const baseEnv = { ...process.env, ARDIA_BACKGROUND: "1", ARDIA_DATA_DIR: dataDir, RUST_LOG: "info", [RUN_MARKER]: randomUUID() };
    const { command, args, ardiaArgs, env, xvfb, compositor } = displayLaunch(
      { xvfb: options.xvfb, wayland: sway, noSandbox: options.noSandbox, compositor: options.compositor },
      layout.launcher,
      baseEnv,
    );

    launch = { launcher: layout.launcher, args: ardiaArgs, env, cwd: layout.runtime, xvfb, compositor };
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

    if (sway) {
      const tools = { swaymsg: options.swaymsg, grim: options.grim, wtype: options.wtype, procRoot: options.procRoot, frameTimeoutMs: options.frameTimeoutMs };
      await verifyWaylandPage({ sway, server, outRoot, runtime: layout.runtime, pids: () => (family ? family.pids() : []), exited: () => exitInfo, results, tools });
    } else {
      const display = options.xvfb
        ? xDisplayOf(markedEnvirons(env[RUN_MARKER]), process.env)
        : { DISPLAY: process.env.DISPLAY ?? "", XAUTHORITY: process.env.XAUTHORITY ?? "" };
      const paint = await waitForPaint(display, options.sampleScreen ?? sampleScreenWithX11, Date.now() + (options.paintSeconds ?? 30) * 1000);
      if (exitInfo) throw new Error(`Ardia exited early (code=${exitInfo.code}, signal=${exitInfo.signal}) while the smoke checked its page painted`);
      results.push(paintVerdict(paint, options.allowUnpainted));
    }

    if (info.handsOff && basename(info.chrome) === PACKAGED_BROWSER) {
      rmSync(join(dataDir, "Chromium", "SingletonSocket"), { force: true });
      const handOff = async (label, url) => {
        const launch = await runLaunch(layout.launcher, [...ardiaArgs, url], layout.runtime, env, 45_000);
        if (launch.code !== 0) throw new Error(`a ${label} exited ${launch.code ?? launch.signal}: ${launch.output.trim().slice(-600)}`);
        if (!launch.output.includes(HAND_OFF_MARKER)) throw new Error(`a ${label} never handed off: ${launch.output.trim().slice(-600)}`);
        const handDeadline = Date.now() + 30_000;
        while (Date.now() < handDeadline) {
          if (exitInfo) throw new Error(`Ardia exited (code=${exitInfo.code}) after a ${label} handed it ${url}`);
          tabs = await client.request(reqId, "list_tabs", {});
          reqId += 1;
          const handed = Array.isArray(tabs) ? tabs.find((item) => item.url === url) : null;
          if (handed) return handed;
          await waitTick(150);
        }
        throw new Error(`a ${label} handed off but ${url} never opened in the running Ardia`);
      };
      const secondUrl = `${server.url}?second-launch`;
      const second = await handOff("second launch with the singleton socket gone", secondUrl);
      results.push(`PASS  second launch with the singleton socket gone -> handed ${secondUrl} to the running Ardia (${second.id}), exit 0`);
      const thirdUrl = `${server.url}?third-launch`;
      const third = await handOff("third launch after the hand-off released the singleton", thirdUrl);
      results.push(`PASS  third launch after the hand-off released the singleton -> handed ${thirdUrl} to the running Ardia (${third.id}), exit 0`);
      const bare = await runLaunch(layout.launcher, ardiaArgs, layout.runtime, env, 45_000);
      if (bare.code !== 0 || !bare.output.includes(HAND_OFF_MARKER)) {
        throw new Error(`a launch without a link after the hand-off released the singleton exited ${bare.code ?? bare.signal}: ${bare.output.trim().slice(-600)}`);
      }
      if (exitInfo) throw new Error(`Ardia exited (code=${exitInfo.code}) after a launch without a link`);
      results.push("PASS  launch without a link after the hand-off released the singleton -> reported the running Ardia, exit 0");
      const headlessArgs = ["--headless=new", `--user-data-dir=${join(dataDir, "Chromium")}`, ...(options.noSandbox ? ["--no-sandbox"] : []), "about:blank"];
      const headless = await runLaunch(info.chrome, headlessArgs, layout.runtime, env, 45_000);
      if (headless.code !== PROFILE_IN_USE_EXIT || !PROFILE_IN_USE_LINE.test(headless.output)) {
        throw new Error(`a headless launch on the running Ardia's profile exited ${headless.code ?? headless.signal} instead of refusing it: ${headless.output.trim().slice(-600)}`);
      }
      if (exitInfo) throw new Error(`Ardia exited (code=${exitInfo.code}) after a headless launch on its profile`);
      results.push(`PASS  headless launch on the running Ardia's profile -> refused with exit ${PROFILE_IN_USE_EXIT}, the running Ardia kept it`);
    } else {
      const why = info.handsOff ? `the browser is named ${basename(info.chrome)}, and Chromium kills a running chrome whose singleton socket is gone` : "the engine has no second-launch hand-off";
      results.push(`SKIP  hand-off launches (second, third, without a link, headless) -> ${why}`);
    }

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
    if (sway) {
      if (/starting again on X11/.test(stderrText)) throw new Error("the app host fell back to X11 instead of running on Wayland");
      results.push(`PASS  pages ran natively on Wayland (${sway.name})`);
    }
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
      try {
        if (sway) {
          try {
            writeFileSync(join(outRoot, "sway.log"), sway.log(), "utf8");
          } catch (error) {
            results.push(`INFO  could not write sway.log: ${error.message}`);
          }
          await sway.stop();
        }
      } finally {
        if (swayRuntime) rmSync(swayRuntime, { recursive: true, force: true });
      }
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
