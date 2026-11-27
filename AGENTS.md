# AGENTS.md — Shellbay (`ghosttyintheshell`)

Instructions and engineering standards for coding agents working in this repository.

## 1. Project Overview & Source of Truth
- **App:** **Shellbay** (`ghosttyintheshell`), a native macOS terminal command & multi-host SSH fleet manager.
- **Specs:**
  - `ghosttyintheshell_app_brief.md` — functional requirements.
  - `ui/01-*.png` … `ui/19-*.png` — authoritative visual & interaction mockups (dark mode, light mode, modals, context menu, states, and narrow/mobile responsive layout).
  - `PLAN.md` — phased implementation roadmap.

## 2. Tech Stack & Build Environment
- **Language:** Rust (`edition = "2024"`).
- **UI:** `gpui` with **`features = ["runtime_shaders"]`** enabled.
  - *macOS build constraint:* Development machines may only have macOS Command Line Tools without full Xcode (`/Applications/Xcode.app`), where `xcrun metal` is unavailable. Keep `runtime_shaders` enabled so builds succeed without Xcode.
- **Terminal Engine:** [`libghostty-vt`](https://docs.rs/libghostty-vt) (C ABI 1.0, MIT).
  - Prefer static linking (`libghostty-vt.a` / release XCFramework) for portable `.app` bundles.
  - **Threading rule:** `libghostty-vt` types are `!Send` and `!Sync`. Never share a `Terminal` across threads or wrap it in `unsafe impl Send/Sync`. Own each terminal instance on its dedicated PTY/VT OS thread and communicate with the GPUI thread exclusively via bounded channels.
- **Dependencies:** Keep `Cargo.toml` minimal. Do not pull in webviews, Electron, or redundant terminal parsers.

## 3. Core Engineering Targets (Non-Negotiable)

### Speed
- **Cold launch:** `< 150 ms` to interactive window (release).
- **Input latency:** `< 8 ms` p95 keystroke-to-glass on local PTYs.
- **UI responsiveness:** Never perform blocking PTY I/O, process spawning, file I/O, or VT parsing on the GPUI main thread.
- **Frame coalescing:** Coalesce high-frequency PTY output bursts on the VT worker thread and push viewport snapshots at display cadence (`<= 120 Hz`). Render only visible viewport cells and dirty regions.
- **Instant UI feedback:** Sidebar filtering, `user@host:port` parsing, and modal `RUNS` previews must complete in `< 1 ms`.

### Security
- **No shell injection in SSH:** Always execute `/usr/bin/ssh` with explicit argument arrays (`Command::new("ssh").args(...)`). Never pass SSH user, host, port, identity file, or extra options through `sh -c`. Always place `--` before the `user@host` target to prevent option injection via crafted hostnames.
- **Safe command spawning:** Apply `working_dir` via `Command::current_dir` and `env` via `Command::env` directly on the child process—never interpolate env values or paths into a shell command string.
- **Paste hygiene:** Validate pasted data via `libghostty-vt`'s paste-safety helpers and honor bracketed paste mode.
- **Zero secret persistence or logging:** Never store SSH passwords/passphrases. Never write environment variable values, terminal screen contents, or sensitive CLI flags to logs.
- **File permissions & atomic writes:** Config directory must be `0700`; config files must be `0600`, written atomically (write temp file in same directory → `sync_all` → `rename`).
- **Process isolation & teardown:** Spawn every session in a new process group (`setsid`). On Stop, pane close, Restart, or app exit, signal the entire process group (`killpg` with `SIGHUP`/`SIGTERM`, then `SIGKILL` after a short timeout) so no orphaned child processes remain.

### Efficiency
- **Idle CPU:** `< 0.5%` when terminals are idle. Use event-driven OS polling (`kqueue`/`poll`) on PTY file descriptors—never busy-loop or poll at fixed sub-second intervals when idle. Run the 1 Hz uptime clock only while at least one session is active.
- **Bounded memory:** Cap per-terminal scrollback (default `10,000` lines, configurable) and bound inter-thread channel capacities so high-volume log streams (`docker compose logs -f`) apply backpressure instead of growing memory unboundedly.
- **Allocations on hot paths:** Reuse read buffers (`16–64 KiB`) on PTY worker threads and reuse cell-run/snapshot buffers where practical to avoid per-frame heap churn.

## 4. Architecture & Module Conventions
- `src/model/` — Pure, serializable domain types (`Entry`, `CommandConfig`, `SshConfig`, `SshHost`), `user@host:port` parser, SSH `argv` builder, and `RUNS` preview formatter. Must have zero UI or OS dependencies so unit tests run fast.
- `src/storage.rs` — Atomic `0600` JSON persistence under `~/Library/Application Support/Shellbay/`.
- `src/terminal/` — POSIX PTY management, `libghostty-vt` FFI wrapper, per-session worker thread, and snapshot types.
- `src/session/` — Session state machine (`Stopped`, `Connecting`, `Running`, `Disconnected`), multi-host fleet coordinator, broadcast fan-out/exclusion logic, and auto-restart backoff.
- `src/theme.rs` — Dark and Light design tokens matching `ui/01`–`ui/17`.
- `src/ui/` — GPUI views (`shell`, `sidebar`, `header`, `terminal_view`, `splits`, `tabs`, `stopped_card`, `entry_modal`, `context_menu`).

## 5. UI & UX Fidelity Rules
- Match the visual hierarchy, copy, icons, and states in `ui/01`–`ui/19`:
  - **Sidebar:** Grouped `COMMANDS` and `SSH CONNECTIONS` with counts, green/amber/gray dots, hover play/stop, right-click context menu, `N running · Stop all`, and `+ New entry`.
  - **Header:** Sidebar toggle, entry title/subtitle, live status pill, `Splits`/`Tabs` switcher and `Broadcast` toggle (multi-host SSH only), Restart, Edit, and `Start`/`Stop`.
  - **Broadcast:** Contextual banner for connecting / all hosts / `M of N` hosts, plus clickable `BROADCAST` / `EXCLUDED` per-pane tags.
  - **Single-host SSH edit modal:** Hide `Open hosts as` and `Send keystrokes to every host at once` when only 1 host is configured (see `ui/13-delete-confirm.png`).
  - **Delete confirmation:** Always confirm in place in the Edit modal footer (`Delete this entry? [Delete] [Keep]`).
  - **Themes & responsiveness:** Every new component must support both Dark and Light theme tokens and degrade cleanly at narrow window widths (`ui/18`–`ui/19`).

## 6. Verification Checklist Before Finishing Any Phase
1. `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` pass with zero warnings.
2. `cargo test` passes, including security tests (SSH flag/shell injection, `user@host:port` edge cases, atomic `0600` persistence) and `libghostty-vt` integration tests.
3. No `unsafe` blocks outside the thin `libghostty-vt` FFI and POSIX PTY boundary, each with a `// SAFETY:` comment explaining the invariant.
4. Manual check that stopping sessions or quitting the app leaves zero orphaned child processes (`ps` check).
5. Visual check against the relevant `ui/*.png` screenshots in both Dark and Light modes.
