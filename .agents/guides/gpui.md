# GPUI Engineering Guide

Hard-won rules and pitfalls for the Rust/GPUI desktop app in `crates/` and `third_party/gpui`.

## Fast Checks and Push Requirements

- **One-minute check**: `scripts/check-fast.sh`
- **Pre-push check**: `scripts/gpui-checks.sh --touched fmt lint clippy test` (runs through `scripts/agent/run` to take a cargo slot or offload to CI when local slots are busy).
- **Non-macOS `cfg` paths**: the macOS push guard never compiles `cfg(not(target_os = "macos"))`, `linux`, or `windows` code. Whenever a push touches non-macOS `cfg` paths, also run `scripts/agent/run --ci --runner ubuntu --timeout 3400 -- scripts/gpui-checks.sh --crates <crate> clippy test` (or `scripts/gpui-cross-check.sh linux|windows [check|clippy]`). Unsupported platform code belongs behind an explicit `cfg` seam, never a silent no-op.
- **Ubuntu app tests need Secret Service**: `scripts/agent/run --ci --runner ubuntu` installs the GPUI Linux packages and runs the command inside `dbus-run-session` with an unlocked `gnome-keyring-daemon`, as `.github/workflows/gpui.yml` does. Running `ardia-app` tests anywhere else on Linux, start that keyring first.
- **Metal Toolchain**: a fresh Mac fails GPUI builds with `cannot execute tool 'metal' due to missing Metal Toolchain`. Fix once per machine: `xcodebuild -downloadComponent MetalToolchain`.
- **Two apps on one profile**: running legacy React Native Ardia and GPUI Ardia simultaneously on the same profile is unsupported; keep ownership-first boot and bounded drain/`_exit`.

## Parity Rule

- Match Dia and the legacy app (`git show mac-rn-final:<path>` for legacy reference) in look, copy, controls, native AppKit behavior (real `NSMenu` pop-ups, positions, animations), and edge cases.
- Judge parity from **code as well as captures**: read the reference implementation down to the bottom, cover every setting branch, and cite old and new `file:line`.
- "Matches the old app" is never a reason to keep a visible bug: fix real bugs minimally and list deliberate differences.
- Check every layout and mode (vertical/horizontal tabs, docked/floating sidebar, minimalism on/off, light/dark, nested groups) — default-only is never a pass.

## Rendering, Color, Shadows, and Glass

- **`CAMetalLayer` color space**: `setPixelFormat` sets an implicit color space when none was set (`BGRA8Unorm` -> `kCGColorSpaceSRGB`, `RGBA16Float` -> `kCGColorSpaceExtendedLinearSRGB`). A `BGRA8` layer and `MTKView` are sRGB-managed, not display-native. Always tag `kCGColorSpaceExtendedSRGB` (or `ExtendedDisplayP3`) *after* `setPixelFormat` on `RGBA16Float` layers so gamma-encoded shader output does not wash out.
- **Glow and gradient precision**: compare soft glows and dark gradients only from lossless float readback (Metal texture readback, `CARenderer` into `rgba16Float`, or `cargo test -p ardia-app --lib power_up::glow_pixels`) — never from 8-bit `screencapture` or recordings, which quantize and hide Core Animation's float blur banding. Note: `CARenderer` textures come out bottom-up (flip rows before comparing).
- **Shadow sigma**: `CALayer.shadowRadius` equals Gaussian sigma in points, matching GPUI's `BoxShadow.blur_radius` 1:1 (GPUI paints `3 * sigma` out). Port shadow radii 1:1 — never double them. Headless `CARenderer` / `CALayer.render(in:)` render no shadows on macOS; verify shadows in a real WindowServer capture.
- **Overlays over Linux and Windows pages**: pages there are native child windows that draw above anything GPUI paints, so every overlay that can float over a page must carry `web_slot::page_hole`. The engine cuts the holes out of the page window (`SetWindowRgn` on Windows; `views::Widget::SetShape` on Linux, never raw XShape, which Chromium resets on every resize).
- **Shortcuts over a focused Linux page**: the page's X window gets the keys, not GPUI, so reserved commands reach Ardia only through the engine's `preHandleKey` question (`AppCoordinator::take_linux_page_shortcut`). A new reserved command needs no extra wiring, but a keystroke the page must keep (like Ctrl+Shift+C in focused DevTools) belongs in `ac_linux_page_shortcuts.h`.
- **Underlay glass alpha**: `gpui_macos` `Underlay::view_alpha` computes native alpha `a / (a + b - ab)` using `MacWindowState::unpainted_base`. Shadows in GPUI paint under their own box, so a soft shadow under 0.5 translucent glass darkens the glass (~`shadow_alpha / 2`) and can invert light tiles.

## Parallel Test and Shared-Tree Traps

When a GPUI test flakes only in parallel runs or a race lab passes vacuously, check these first:

- **`CARGO_TARGET_DIR`**: never share a target dir across checkouts or trees (cargo maps trees to the same artifact slots and silently builds stale code). Keep per-agent targets under the git-ignored `target/<name>` inside your checkout so `scripts/agent/run` CI snapshots never upload them.
- **`rustfmt` recursion**: `rustfmt --edition 2024 <file>` reformats every out-of-line `mod x;` child file it declares. Use `--check` on files with `mod` declarations and edit only your own lines.
- **Race lab (`race_lab::explore`)**: ends immediately once nothing is pending; model late engine events via `lab.add_worker(...)`, not ad-hoc injections. Never gate product code on a FIFO path that product code can unlink (use a symlink to a hidden FIFO).
- **Process-wide state and `ControlScope`**: every `MockBrowserEngine` mints tab IDs starting at 1, so process-wide statics keyed by engine tab ID collide across parallel tests. Put per-coordinator state in `coordinator::Bridge` and control state in `control_scope::PerScope`. Every `ardia-app` test that builds an `AppCoordinator` and opens links or runs decide hooks must enter `ControlScope::isolated()` first.
- **Telemetry count leaks**: telemetry counts are process-wide per consent period. Hold the telemetry serial lock in labs and use `test_client::quiet_unless_counting()` in fixtures. Never point a process-wide path at a broken location to provoke an error — split the function to take an explicit test-local path and consent.
- **Motion clock**: `ardia-ui` sidebar motion must read `sidebar::motion_clock::now()`, never `Instant::now()`, so deterministic films don't flake under load. `Browser::settle_rows` must wait on `list_motion::in_motion`, drag settles, and the pager.
- **Frame-mixing reads**: in `ardia-ui` tests, `cx.run_until_parked()` can draw another frame mid-animation. Don't compare scene state captured before `run_until_parked()` with `debug_bounds` captured after.
- **Random-data assertions**: compute false-positive probabilities (e.g. a 3-byte substring in KB of ciphertext or 8-bit checksum collisions happen ~1/256 runs). Assert exact values or derive inputs deterministically.
- **FSEvents watcher tests**: `config_settings`, `plugins` hosted, `shared_folders`, and `folder_watch` can flake under heavy machine load or non-GUI SSH sessions; verify alone against base or run with `GPUI_CHECKS_CI=1`.

## Accessibility Tree (AccessKit)

- AccessKit exposes nodes only when they have both an ID and a role.
- Elements using `on_mouse_down` instead of `on_click` must call `.aria_pressable()` (set by `a11y_button`) to advertise `AXPress`.
- The first AX query only activates the tree; query again to read nodes. Skip `AXWindow` nodes when matching button labels (window titles can collide with button labels like `"New Tab"`).
- In Rust tests, use `window.activate_a11y_for_tests()`, `a11y_tree_for_tests()`, and `perform_a11y_action_for_tests(node, Click)` (see `crates/ardia-ui/src/tests/a11y_labels.rs`).

## Benchmarking and Crash Debugging

- **Hidden windows present no frames**: under `ARDIA_BACKGROUND=1`, GPUI never starts a display link for occluded windows — `frames.*` stays empty and `hidden_frames::keep_drawing` ticks only every 250 ms (4 fps, ~8 wakeups/s). Measure main-thread run-loop turns (`AC_BENCH_TURNS`, dump on `SIGUSR1`) with p99 over a fixed nominal frame count, not raw turn count.
- **Local release binary names**: local GPUI builds have executable `ardia` (lowercase), bundle ID `dev.ardia.browser`, and no `ArdiaMacApp` plist key. Always read `CFBundleExecutable` and record exact PIDs — never `pgrep -f Contents/MacOS/Ardia`.
- **Ad-hoc signing for scratch benches**: Developer ID re-signing fails over non-interactive SSH (locked keychain) and fails to launch with production entitlements lacking a provisioning profile (POSIX 163). Strip restricted entitlements and sign ad hoc (`codesign --force --deep --sign -`) when running scratch copies with `--use-mock-keychain`.
- **Launch profiling**: use `ARDIA_TEST_TELEMETRY_ENDPOINT=http://127.0.0.1:<port>/...` (honored on scratch data dirs in release builds) for `perf_launch` phases, and `acsample` (DYLD-inserted) rather than `sample` (which attaches too late).
- **LLDB crash debugging**: `lldb` cannot attach over SSH on macOS (non-interactive debug permission), so run `lldb --batch -s cmds -- <binary>` in a local shell. Set breakpoints on `objc_exception_throw`, `__cxa_throw`, `abort`, and `rust_panic` (never regex `abort_on_dtor_unwind`, which matches normal TLS teardown). Unanswered WebKit completion handlers raise an `NSException` inside Rust TLS destructors and abort silently without invoking Rust's panic hook; wrap handlers with `webkit::answer::Answer`.
