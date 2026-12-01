# Shellbay

A native macOS terminal command, multi-host SSH fleet, and multi-command AWS session manager built with **Rust**, **GPUI**, and **[libghostty-vt](https://mitchellh.com/writing/libghostty-1-0)**.

## Features

- **Local Commands**: Save recurring dev servers, log tailers, and scripts with a working directory, `KEY=VALUE` environment variables, and optional automatic restart on exit with backoff.
- **Single & Multi-Host SSH Fleets**: Manage one or many hosts per entry with smart `user@host:port` (and IPv6) paste parsing, identity file, extra SSH options, and a live `RUNS` command preview.
- **Splits, Tabs & Maximize**: Switch live multi-pane sessions seamlessly between an adaptive **Splits** grid and a **Tabs** strip, maximize/restore any individual pane, and reconnect or close individual panes without disturbing siblings.
- **Broadcast Input Mode**: Fan out keystrokes and paste to all active panes simultaneously, with clickable per-pane `BROADCAST` / `EXCLUDED` tags to opt individual hosts or panes out.
- **Multi-Command AWS Sessions**:
  - **Sequential mode**: Run ordered commands (`set -e`) in one terminal with `AWS_PROFILE` and `AWS_REGION` injected via process environment.
  - **Parallel mode**: Run optional pre-flight setup commands (such as `aws sso login`) in a visible setup pane, then automatically fan out into one terminal pane per session command on exit `0`.
- **Per-Category Folders & Entry Duplication**:
  - Organize **Commands**, **SSH Connections**, and **AWS Sessions** into collapsible folders with aggregate running/connecting status dots, right-click folder actions (`New entry here`, `Rename...`, `Expand`/`Collapse`, `Delete folder` keeping entries at root), and `Move to folder` in the entry context menu and entry modal.
  - Search filters across both entry fields and folder names, auto-expanding folders with matches.
  - Duplicate any entry within its category and folder (with smart non-colliding `copy` / `copy 2` naming) via the context menu, Edit modal, header button, or `⌘D`.
- **GPU-Rendered Terminal Engine & Selection**: Powered by [libghostty-vt 1.0](https://lib.ghostty.org/vt/installing.html) (`1.0.1` SIMD-accelerated VT parser) on dedicated OS worker threads with `libc::poll` I/O, 120 Hz frame coalescing, bounded scrollback (`10,000` lines default), mouse text selection (click-drag, double-click word, triple-click line, `Shift+Click`, `⌘C` copy), draggable scrollbars, and `DEC 2004` bracketed-paste tracking (raw paste at SSH password prompts, bracketed paste inside shells).
- **Native macOS Experience**: Native titlebar, zoom-to-fill-screen maximize, Dark & Light themes with macOS appearance sync, a responsive narrow-window sidebar drawer, full `Tab` / `Shift+Tab` keyboard navigation inside modal forms, and an active-session quit confirmation dialog.

## Security & Process Isolation

- **Shell-free SSH invocation**: Executes `/usr/bin/ssh` directly via `argv` with `--` before `user@host` (rejecting hostnames starting with `-` to prevent flag injection).
- **Safe environment injection**: Passes `working_dir`, `env`, `AWS_PROFILE`, and `AWS_REGION` directly to spawned processes rather than concatenating into shell strings.
- **Credential guardrails**: Never stores SSH passwords or passphrases (relies on `ssh-agent` and identity files) and rejects static plaintext AWS secret keys (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`) in AWS entry env vars.
- **Clean process-group teardown**: Every PTY runs in its own session (`setsid`) and terminates the entire process group (`killpg` with `SIGHUP`/`SIGTERM` → `SIGKILL` fallback) on Stop, pane close, Stop all, and `⌘Q`—including nested child processes such as `session-manager-plugin`.
- **Atomic config persistence**: Saved at `~/Library/Application Support/Shellbay/config.json` with `0700` directory and `0600` file permissions via atomic temp-file rename.

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `⌘↵` | Start or stop the selected entry |
| `⌘N` | Create a new entry |
| `⌘D` | Duplicate the selected entry (in its category & folder) |
| `⌘F` | Focus the sidebar filter |
| `⌘B` | Toggle the sidebar (or narrow-window drawer) |
| `⌘1`–`⌘9` | Focus pane or tab 1–9 |
| `⌘[` / `⌘]` or `⌃Tab` / `⌃⇧Tab` | Cycle focus across panes |
| `⌘W` | Close the active pane |
| `⌘C` / `⌘V` | Copy selected terminal text (or visible output) / paste (respecting `DEC 2004` bracketed-paste mode) |
| `Tab` / `⇧Tab` | Move forward / backward through fields, checkboxes, and buttons in modal forms (`Space` / `Enter` to activate) |
| `Esc` | Close modal/menu/drawer, clear terminal text selection, or restore a maximized pane |
| `⌘Q` | Confirm if sessions are running, then cleanly stop all sessions and quit |

## Prerequisites

- **macOS 13+** (Apple Silicon or Intel) with Xcode Command Line Tools (`xcode-select --install`). Full Xcode is not required—GPUI compiles Metal shaders at runtime (`runtime_shaders`).
- **Rust** (edition 2024 toolchain via Homebrew or `rustup`).
- **libghostty-vt XCFramework**: Download the official macOS XCFramework from the [libghostty-vt installation guide](https://lib.ghostty.org/vt/installing.html) and unpack it at:
  ```text
  vendor/ghostty-vt/ghostty-vt.xcframework/
  ```
  `build.rs` auto-detects `macos-arm64_x86_64/libghostty-vt.a` and statically links it.

## Build, Test & Package

```bash
# Run formatting, lints, and unit/integration tests
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test

# Run in development mode
cargo run

# Build and sign the release macOS .app bundle (target/Shellbay.app)
./scripts/bundle.sh

# Optionally sign with a Developer ID identity
CODESIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" ./scripts/bundle.sh
```

Launch the built bundle directly with:

```bash
open target/Shellbay.app
```

## Project Structure

```text
├── Cargo.toml           # Rust edition 2024, GPUI (runtime_shaders), serde, libc
├── build.rs             # Auto-detects & statically links libghostty-vt.a
├── Info.plist           # macOS .app bundle manifest
├── assets/AppIcon.icns  # Multi-resolution macOS app icon
├── scripts/bundle.sh    # Release build + Shellbay.app assembly + codesign
├── PLAN.md              # Phased implementation roadmap
├── AGENTS.md            # Speed, security, and efficiency engineering guardrails
└── src/
    ├── main.rs          # GPUI window setup & macOS zoom-to-fill-screen config
    ├── storage.rs       # Atomic 0700/0600 JSON configuration store
    ├── theme.rs         # Dark & Light palettes + 16-color ANSI tables
    ├── model/           # Entry types (Command, SSH, AWS), parsers, safe LaunchSpec builders
    ├── terminal/        # libghostty-vt FFI, VtSurface, POSIX PTY, Waker-based VT worker
    ├── session/         # SessionManager, multi-pane orchestration, broadcast fan-out
    └── ui/              # ShellbayApp, Sidebar, Header, StoppedCard, EntryModal, TerminalView, MultiHost
```
