# AGENTS.md

Ardia is a macOS-first Chromium browser (GPUI/Rust desktop app in `crates/`, ArdiaCore Chromium framework in `engine/`, Expo phone app in `apps/phone/`, shared web UI/demo in `apps/browser/`).

This file holds universal rules and pointers. Read the domain guide in `.agents/guides/` or the nearest nested `AGENTS.md` before working in that area.

## Knowledge & Anti-Scatter Rule

- **Everything that helps any contributor or agent belongs in this repo**, never in private scratch files or local agent memory:
  - Reusable workflows -> `.agents/skills/<name>/SKILL.md` (`.claude/skills` symlinks here so Claude Code, Codex, T3 Code, Cursor, and Antigravity share one copy).
  - Engineering rules & gotchas -> `.agents/guides/` (or the nearest subsystem `AGENTS.md` / `README.md`).
  - Local machine memory holds *only* personal hostnames, credentials, and individual preferences.
- **The system heals itself.** When something goes wrong (a shipped bug, a flaky test, a build collision, a misleading doc, or a review catch), fix the root cause in the code, script, guard, or guide in the same PR so the next person cannot hit it. Never paper over failures or skip/retry flakes — drive time from an injected clock and prove fixes under parallel load.

## Hard Rules

- **No comments in code.** Never write comments (`//`, `/* */`, `#`, `<!-- -->`, doc comments) in any source, script, or config file. Name things so code reads itself and put the "why" in the commit message. Only tool-read directives stay: shebangs, license headers, compiler/linter/type directives (`@ts-expect-error`, `eslint-disable`, `#pragma`, `swiftlint:`, `# noqa`), and a script's `--help` header. Enforced by `node apps/browser/src/conventions.test.mjs`.
- **The Chromium build cache is sacred.** Never delete or clean `~/chromium-build/chromium_git/chromium/src/out`, and never run `gclient sync` or `gn clean` (a full rebuild costs ~5 hours). When a fix belongs in `engine/`, make it in-branch, run an incremental build via `scripts/agent/engine-build` under the chromium lock (or Engine CI for Linux/Windows), and publish the updated engine rather than hacking around it in UI code.
- **Never steal focus or touch user data.** Launch test builds only as hidden instances (`open -g -n --env ARDIA_BACKGROUND=1 --env ARDIA_DATA_DIR=<short scratch dir under ~> ...`). Never touch live profiles, keychain, sync folders, the general pasteboard, `~/Downloads`, `~/Documents`, or `~/Desktop`, and never click system permission dialogs. Scrub `Chromium/Singleton*` and `Chromium/ardia-profile-owner` and disable sync before launching on any copied profile.
- **AI only through the plugin.** The base browser contains and runs zero AI code. AI ships as an opt-in first-party plugin using public extension points only. Phone exceptions (Browse for Me, Pinch to Summarize) are documented in `apps/phone/`.
- **No attribution lines.** Commit messages and PR descriptions carry no `Co-Authored-By: Claude...`, `Generated with ...`, or session-link lines.
- **No unrequested releases or public deploys.** Never cut/publish a release, deploy outside CI, or post publicly unless explicitly asked. Scheduled/background jobs stop at a PR (`full-stop`).

## Standard for Every Change

Every change must look right, run faster, fail gracefully, and pipe cleanly.

- **Move fast & work in parallel.** Don't break work into artificial phases or ask about details you can decide. Run independent checks, builds, and subagents in parallel; only timing measurements run sequentially and interleaved with their control.
- **Goals run until met.** A target ("until 10/10", "until green") continues iterating (fix -> measure -> re-check) until reached or blocked on a user decision. In perf loops, merge only changes that beat run-to-run variance on-device with zero regressions.
- **Every bug gets three questions.** Answer in the PR: (1) why it happened, (2) why no test/check/review caught it, (3) where siblings sit — search and reproduce them, fix a sibling here only when it shares the fixed code path, and file the rest as their own issues.
- **Reviews shrink PRs, never grow them.** A review round (Codex/Sol, CodeRabbit, Greptile, human) fixes regressions in the intended change and nothing else: hardening for other paths, platforms, or rare states, and siblings outside the code path, go to follow-up issues. Cap at 2 rounds (a 3rd only for an open blocker in security, data loss, or concurrency, with a repro). If a PR grows past ~3× its first reviewed diff, stop and simplify or split it before another round.
- **Dia parity with numbers.** Match Dia's UI and UX (`spec/dia-parity.md`, `spec/dia-spec.md`) with Arc's sidebar layout; verify against captures in the same crop and state across layouts and modes (vertical/horizontal tabs, docked/floating sidebar, minimalism, light/dark, nested groups). High-frequency interactions stay instant and snappy with zero bounce or overshoot; rare large transitions may use soft springs and glass.
- **Verify on the real path before pushing.** Start fixes from a failing real-path test or real-input reproduction (`cua-driver` or `ARDIA_TEST_INPUT=1` control socket), confirm it fails with the fix reverted, and attach before/after proof for user-visible changes. Run checks in proportion:
  - Rust (`crates/`): `scripts/gpui-checks.sh --touched fmt lint clippy test` (via `scripts/agent/run`); also run `--ci --runner ubuntu` when touching `cfg(not(macos))` paths.
  - Shared UI (`apps/browser`, `packages/`): `node apps/browser/src/conventions.test.mjs`, package tests, and `tsrs` typecheck.
  - Phone (`apps/phone`, `packages/phone`): build full iOS/Android app targets for native Swift/Kotlin changes; keep iPhone and Android at feature parity (`apps/phone/AGENTS.md`).
  - Security & telemetry: add boundary rows in `apps/browser/src/boundaries.json` for untrusted inputs, and add consent-gated counts/timings/error events (`crates/ardia-telemetry`) with zero URLs, titles, or free text.
- **Issues first, clean git hygiene, manual merge on green gate.** Every PR closes an issue (`Closes #N`). Use a git worktree (`scripts/agent/worktree-setup <dir>`) for isolated PRs, keep per-agent `CARGO_TARGET_DIR` inside `target/<name>`, stage only your own hunks, never pipe `git push` through `tail`/`head`, avoid polling GitHub (use `scripts/agent/land --watch <pr>`), label `land` only when completely ready, and merge by hand (`gh pr merge <pr> --squash`) once the Land gate is green.

## Guides & Skills Map

Load the relevant guide or skill on demand before starting work in that area:

| Area | Read this |
| --- | --- |
| Architecture, stack, ArdiaCore map, UX decisions | `.agents/guides/architecture.md` |
| GPUI checks, rendering/color/shadows, AX tree, test traps, lldb | `.agents/guides/gpui.md` |
| Chromium engine builds, locks, CI, publishing, siso rescue | `.agents/guides/engine.md` |
| Hidden instances, `cua-driver`, filming, glass parity, launch vars | `.agents/guides/verification.md` |
| Worktrees, push guard, stacked PRs, PR media, landing, Codex review | `.agents/guides/git-and-prs.md` |
| Nightly/stable releases, perf gate, site deploys, symbolication | `.agents/guides/releasing.md` |
| Phone (iOS + Android) rules & known gaps | `apps/phone/AGENTS.md` |
| Workflow skills (`full-send`, `full-stop`, `babysit-pr`, `sol-loop`, `council`, `modernize`, `takeover`, `file-pr`, `leaving-pr-comments`, `verify-ui`, `screen-recording-analysis`, `live-progress`, `release`, `stats`) | `.agents/skills/<name>/SKILL.md` |
| Design, motion & GPUI reference skills (Emil Kowalski + `gpui-*`) | `.agents/skills/<name>/SKILL.md` (repo rules win on any conflict) |
| CLI & native GUI skills (`ardia`, `cua-driver`) | Installed/updated via `ardia skills install --auto` |

## Repo Map

- `crates/`: GPUI desktop app (`ardia-app`, `ardia-ui`, `ardia-state`, `ardia-theme`, `ardia-telemetry`, `ardia-profile`, `ardia-engine`, `ardia-shell`); `third_party/gpui/` vendored GPUI fork.
- `engine/`: ArdiaCore (`engine/chromium` `//chrome/browser/ardia`, `engine/ardiacore` `//ardia/core`, `engine/ardiacore-linux`, `engine/patches`).
- `spec/`: cross-cutting product specs (`dia-parity.md`, `dia-spec.md`, `privacy.md`, `config.md`, `control-socket.md`, `automation.md`, `cli.md`, `feedback.md`, `omnibox-ux.md`, `peek-motion.md`, `onboarding-redesign.md`, `engine/`, `known-issues/`, `research/`).
- `assets/brand/`: Ardia brand marks and icon build scripts.
- `apps/phone/`, `packages/phone/`: Expo iOS + Android apps (`apps/phone/AGENTS.md`, `ARCHITECTURE.md`) and native Swift/Kotlin modules.
- `apps/browser/`, `apps/desktop/`, `packages/{ardiacore,core,core-rs,demo,demo-shell,hostapi,import,plugin-broker,shaders,sync}`: shared cores, host API schema, web demo, and shared desktop UI.
- `apps/site/` (`ardia.dev`, with release notes in `src/content/release-notes/`), `apps/docs/` (`docs.ardia.dev`), `apps/dashboard/`, `apps/videos/`, `infra/`, `extras/`, `scripts/`, `patches/`, `version.env`.
