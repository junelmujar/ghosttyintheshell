# Shellbay (`ghosttyintheshell`) — Implementation Plan

Native macOS terminal & SSH fleet manager built with **Rust**, **GPUI**, and **[libghostty-vt 1.0](https://mitchellh.com/writing/libghostty-1-0)**.

Reference specs:
- Functional brief: `ghosttyintheshell_app_brief.md`
- Visual & interaction specs: `ui/01-*.png` through `ui/19-*.png`
- Engineering & agent guardrails: `AGENTS.md`

---

## Architecture & Technical Decisions

### Core Stack
- **Language:** Rust (`edition = "2024"`).
- **UI Framework:** `gpui` with the `runtime_shaders` feature enabled so Metal shaders compile at runtime without requiring full Xcode (`/Applications/Xcode.app`) on Command Line Tools–only macOS setups.
- **Terminal Emulation:** [`libghostty-vt`](https://docs.rs/libghostty-vt) (C ABI 1.0, MIT licensed; static link via `libghostty-vt.a` / release XCFramework or `pkg-config`). Handles SIMD-accelerated VT escape parsing, Unicode width, scrollback, resize reflow, selection endpoints, input/mouse/focus encoding, render states, and paste-safety validation.
- **PTY Layer:** Native POSIX PTY (`openpty` / `forkpty` via `libc` or a thin wrapper) with dedicated process groups (`setsid` / `killpg`) so stopping a session terminates all child processes cleanly.
- **Persistence:** Atomic JSON configuration under `~/Library/Application Support/Shellbay/config.json` (permissions `0600`).

### Threading & Rendering Model
- `libghostty-vt` types are `!Send` and `!Sync` per the [Rust binding documentation](https://docs.rs/libghostty-vt).
- Each running terminal session (or a sharded VT actor pool) owns its `libghostty-vt` `Terminal` instance and PTY file descriptor on a dedicated OS thread.
- The worker thread reads PTY output in bounded chunks, feeds bytes into `libghostty-vt`, and emits coalesced, dirty-tracked viewport snapshots (at most 120 Hz / frame-paced) over a bounded channel to the GPUI UI thread.
- The GPUI terminal element renders only the visible viewport cells, cursor, and active selection—never re-laying out scrollback history on the UI thread.

---

## Performance, Security & Efficiency Targets

### Speed
- **Cold startup to interactive window:** `< 150 ms` (release build).
- **Keystroke-to-glass latency (local PTY):** `< 8 ms` p95.
- **Frame pacing under heavy output (e.g., `yes`, `docker compose logs -f`):** steady `60–120 fps` UI responsiveness; PTY ingestion never blocks the GPUI main thread.
- **VT throughput:** Rely on `libghostty-vt`'s SIMD parser with chunked reads (`>= 16 KiB`–`64 KiB` buffers) and frame-coalesced UI redraw notifications.
- **Sidebar filtering & modal `RUNS` preview:** `< 1 ms` per keystroke.

### Security
- **Zero shell injection for SSH:** Invoke `/usr/bin/ssh` directly via `argv` (`Command::new("ssh").args(...)`)—never interpolate SSH host, user, port, identity path, or extra options through `sh -c`. Explicitly pass `--` before `user@host` so a crafted hostname cannot be parsed as an SSH flag.
- **Safe command execution:** For local `Command` entries, pass `working_dir` via `current_dir` and `env` via `env()` directly on the spawned child rather than string-concatenating `cd` / `KEY=VAL` into a shell string; only invoke the user's login shell (`$SHELL -lc <command>`) for the command string itself.
- **Paste safety:** Validate pasted content using `libghostty-vt`'s paste-safety utilities and bracketed paste mode; guard against accidental multi-line execution in broadcast mode.
- **No credential storage or leakage:** Never store SSH passwords or passphrases; rely on `ssh-agent` / identity file paths. Never log environment variable values, terminal contents, or full SSH commands with sensitive flags to disk.
- **Strict filesystem permissions:** Create config directory with `0700` and config files with `0600` using atomic write-to-temp + `rename`.
- **Clean process teardown:** Place each session in its own process group (`setsid`) and send `SIGHUP`/`SIGTERM` to `-pgid` (with `SIGKILL` fallback) on Stop, pane close, or app exit—zero orphaned processes.

### Efficiency
- **Idle CPU:** `< 0.5%` when sessions are idle (event-driven `kqueue`/`poll` I/O on PTY fds; no busy-wait timers; 1 Hz uptime tick only when at least one session is running).
- **Memory footprint:** `< 40 MB` RSS idle; bounded per-terminal scrollback budget (default `10,000` lines / configurable cap) so long-running log streams cannot grow unbounded.
- **Binary size:** Lean dependency tree (avoid heavy runtime/web frameworks); target `< 15 MB` release `.app` bundle.

---

## Phased Implementation Plan

### Phase 1: Project Scaffold, Domain Model & Persistence
**Goal:** Establish a clean, compiling Rust + GPUI + `libghostty-vt` workspace with tested data models, command builders, and theme tokens.
- Initialize `Cargo.toml` (`edition = "2024"`, `gpui` with `runtime_shaders`, `libghostty-vt` / `libghostty-vt-sys`, `serde`, `serde_json`, `libc`).
- Verify `libghostty-vt` linking on macOS (`arm64` / `x86_64`) via a minimal smoke test that instantiates a `Terminal`, feeds ANSI bytes, and reads back screen cells.
- Implement domain models (`src/model/`):
  - `Entry` (`Command` | `Ssh`), `CommandConfig`, `SshConfig`, `SshHost` (`user`, `host`, `port: u16` default `22`), `MultiHostLayout` (`Splits` | `Tabs`).
  - Smart `user@host:port` paste parser (handles `user@host:port`, `user@host`, `host:port`, IPv6 `[::1]:2222`).
  - Safe `argv` builder for SSH + display formatter for the modal `RUNS` preview (`cd ~/code/storefront && PORT=6006 pnpm storybook`, `ssh -i ~/.ssh/ops_ed25519 ops@web-01.prod.internal`).
- Implement atomic `0600` JSON store (`src/storage.rs`) under `~/Library/Application Support/Shellbay/config.json` with `last_run` timestamps and UI preferences.
- Define dark (`01`–`14`) and light (`15`–`17`) theme token tables (`src/theme.rs`).

**Exit criteria:** `cargo test` passes unit tests for model serialization, `user@host:port` parsing, SSH `argv` safety (including flag-injection cases), and `libghostty-vt` smoke test; `cargo build` launches an empty GPUI window cleanly.

---

### Phase 2: App Shell, Sidebar & Entry CRUD
**Goal:** Deliver the complete, responsive Shellbay chrome, sidebar, context menu, and New/Edit/Delete modal matching screenshots `10`–`14` and `17`–`19`.
- **Window chrome & layout (`src/ui/shell.rs`):**
  - Custom macOS titlebar with traffic lights and **Shellbay** label.
  - Collapsible sidebar toggle in the content header.
  - Narrow-window responsive breakpoint (`18`–`19`): wrapped header controls, vertically stacked panes, and slide-over sidebar drawer.
- **Sidebar (`src/ui/sidebar.rs`):**
  - Live `Filter entries` search box (filters across name, command, and hostnames).
  - Grouped **COMMANDS** and **SSH CONNECTIONS** sections with counts, type icons (`>_`, single monitor, multi-host stack), truncated subtitles (`command`, `user@host`, `X/Y connected`), and status dots (green running, amber connecting/error, gray stopped).
  - Hover quick play/stop button, double-click to start/stop, and right-click context menu (`Start`/`Stop`, `Restart`, `Edit...`, `Duplicate`, `Delete...` per `14`).
  - Footer showing `N running`, red `Stop all`, and `+ New entry`.
- **New / Edit entry modal (`src/ui/entry_modal.rs`):**
  - `Command` / `SSH` segmented type toggle.
  - Command fields: Name, Command, Working directory, Environment (`KEY=VALUE` lines), `Restart automatically when the process exits` checkbox, live `RUNS` preview (`10`).
  - SSH fields: Name, dynamic host rows (`user @ host : port` + `×` remove + `+ Add host`, paste parsing on host field), Identity file, Extra ssh options, conditional multi-host controls (`Open hosts as: Split panes / Tabs`, `Send keystrokes to every host at once`—hidden when only 1 host is present per `13`), live `RUNS` preview (`11`, `12`, `17`).
  - In-place delete confirmation in Edit mode footer: `Delete this entry? [Delete] [Keep]` (`13`).

**Exit criteria:** Full create, edit, duplicate, filter, and delete flows persist across restarts in both Dark and Light themes; narrow-width drawer layout matches `18`–`19`.

---

### Phase 3: Terminal Engine (`libghostty-vt`) & Single-Session Lifecycle
**Goal:** Run real local commands and single-host SSH sessions inside GPU-rendered `libghostty-vt` terminals with full lifecycle UI (`05`–`09`, `16`).
- **PTY & VT worker (`src/terminal/worker.rs`):**
  - Spawn POSIX PTYs in isolated process groups (`setsid`), configure `TERM=xterm-256color`, handle `TIOCSWINSZ` resizes, and feed PTY bytes into a thread-owned `libghostty-vt` `Terminal`.
  - Coalesce dirty viewport snapshots and notify GPUI via async channels without blocking UI frames.
  - Encode keyboard, mouse, focus, and bracketed paste input through `libghostty-vt`.
- **GPUI Terminal View (`src/ui/terminal_view.rs`):**
  - Custom GPUI element rendering monospace cell runs, SGR attributes (bold/italic/underline/inverse/256-color/truecolor), focused solid vs. unfocused dim/hollow block cursor, mouse drag text selection, scrollback wheel/trackpad scrolling, and `⌘C`/`⌘V` copy/paste.
- **Session state machine & chrome (`src/session/`):**
  - **Stopped (`07`, `16`):** Centered summary card (`<Name> is not running`, config key/value table, `Start session` button, `⌘↵ to start or stop` hint).
  - **Connecting (`08`):** Amber header pill (`Connecting · 00:00:00`) and per-pane `Connecting to <host>...` bottom bar.
  - **Running (`05`, `06`):** Green header pill (`Running · HH:MM:SS`), pane header with status dot, command/`user@host`, and `×` close button.
  - **Disconnected / Failed (`09`):** Amber header pill (`Disconnected · HH:MM:SS`), preserved error output, and bottom bar `Could not connect` with `Reconnect` and `Close` buttons.
  - Support `restart_on_exit` (with backoff cap to prevent tight crash loops), `Stop`, `Restart`, `Stop all`, `⌘↵`, and clean `-pgid` cleanup on app exit.

**Exit criteria:** Dev servers (`pnpm dev`), streaming logs (`docker compose logs -f`), interactive shells (`psql`, `ssh`), and failed SSH connections render accurately at 60+ fps with `< 1%` idle CPU and zero orphaned processes on exit.

---

### Phase 4: Multi-Host SSH Views (Splits, Tabs & Maximize)
**Goal:** Support multi-host SSH fleets with live `Splits` ↔ `Tabs` switching and per-pane maximize (`01`–`03`, `15`).
- **Fleet session manager:**
  - Spawn and supervise one PTY/VT worker per host; roll up connection states into sidebar `X/Y connected` subtitles and entry status dots.
  - Closing an individual pane (`×`) terminates only that host's PTY; closing the last remaining host transitions the entry to `Stopped`.
- **Splits layout (`01`, `15`):**
  - Adaptive grid (1 pane full, 2 panes 1×2, 3–4 panes 2×2, >4 balanced grid; single-column vertical stack at narrow widths per `18`).
  - Active pane green border highlight and per-pane maximize/restore button (`↗↙`, `03`).
- **Tabs layout (`02`):**
  - Tab strip showing per-host status dot and short hostname (`web-01`, `web-02`, …).
  - Seamless header `Splits` / `Tabs` toggle preserving all live terminal sessions and scrollback.

**Exit criteria:** 4-host SSH fleet connects concurrently, displays 2×2 splits or tabs, maximizes/restores any pane, and stops cleanly when the final host closes.

---

### Phase 5: Broadcast Input Mode
**Goal:** Fan out keystrokes and paste to all included hosts in a multi-host SSH session with per-host opt-out (`01`, `04`, `08`).
- Wire header `Broadcast` toggle button (shown only for multi-host SSH entries) and initialize state from `entry.broadcast_on_start`.
- Route encoded keystrokes and validated paste payloads from the focused terminal to all connected, non-excluded host PTYs simultaneously.
- Implement per-pane clickable `BROADCAST` (green) / `EXCLUDED` (gray with strikethrough) tag (`04`).
- Render the contextual broadcast banner above the terminal area:
  - Connecting: *"Broadcast is on. Typing will go to every host once it connects."* (`08`)
  - All included: *"Typing goes to all N hosts. Click a host's Broadcast tag to leave it out."* (`01`)
  - Subset included: *"Typing goes to M of N hosts. Click a host's Broadcast tag to leave it out."* (`04`)

**Exit criteria:** Typing in any focused pane fans out simultaneously to all included hosts, skips excluded hosts, and updates the banner count immediately.

---

### Phase 6: Polish, Keyboard Shortcuts, Theme Switching & Packaging
**Goal:** Match every visual and ergonomic detail in the mockups and produce a self-contained macOS `.app` bundle.
- **Themes (`15`–`17`):** System appearance sync + manual Dark/Light switch with tuned ANSI 16-color palettes for both dark and light terminal backgrounds.
- **Keyboard shortcuts:** `⌘↵` (start/stop active entry), `⌘N` (new entry), `⌘F` (focus sidebar filter), `⌘B` (toggle sidebar), `⌘1`–`⌘9` (switch host tabs), pane focus cycling, `⌘W` (close active host pane), `Esc` (close modal/restore maximized pane).
- **Hardening & verification:**
  - Stress-test high-throughput output (`yes`, large log streams) and verify frame pacing and bounded memory.
  - Verify interactive SSH prompts (host-key confirmation, passphrase/2FA prompts) and zero zombie processes after `Stop all` or `⌘Q`.
  - Visual diff pass against all 19 screenshots in `ui/`.
- **macOS packaging:** Add `assets/AppIcon.icns`, `Info.plist`, and `scripts/bundle.sh` to assemble a signed release `target/Shellbay.app` bundle.

**Exit criteria:** Release `Shellbay.app` builds cleanly without Xcode, passes all unit/integration tests, meets the Speed/Security/Efficiency targets above, and visually matches `ui/01`–`ui/19`.

---

## Feature Plan: Multi-Command AWS Session Entries

### Design Summary
An **AWS Session** entry supports two common AWS terminal workflows in one model:
- **Sequential (single terminal):** Run an ordered chain of commands in one PTY (e.g., `aws sso login` → `aws eks update-kubeconfig` → `aws ssm start-session`), stopping on first error and supporting interactive SSO/MFA prompts.
- **Parallel (multi-pane):** Optionally run shared auth/setup commands first, then launch 1..N session commands (e.g., multiple SSM shells, ECS Exec sessions, or RDS port-forwarding tunnels) in Splits or Tabs with optional Broadcast input.

### Phase A: Data Model, Validation & Command Builder
- **Domain types (`src/model/entry.rs`):** Add `EntryKind::AwsSession(AwsSessionConfig)` (backward-compatible serde tag `"aws_session"`) with `profile`, `region`, `working_dir`, `env`, `setup_commands`, `commands: Vec<AwsCommandStep>`, `execution_mode: Sequential | Parallel`, `default_layout: MultiHostLayout`, and `broadcast_on_start`.
- **Safe launch & preview (`src/model/command_builder.rs`):**
  - Inject `AWS_PROFILE` and `AWS_REGION` directly via `LaunchSpec.env` (never string-interpolated into shell commands).
  - Validate profile/region strings against whitespace/control/shell metacharacters and reject static plaintext secret env keys (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`).
  - Provide `build_aws_sequential_launch`, `build_aws_setup_launch`, `build_aws_step_launch`, and `format_aws_preview` with unit tests.

### Phase B: Sidebar, Modal & Stopped Card UI
- **Sidebar & header (`src/ui/sidebar.rs`, `src/ui/header.rs`):** Add an **AWS SESSIONS** section with cloud icon, `profile · N commands` stopped subtitle, `X/Y active` running subtitle, and header `Splits`/`Tabs` + `Broadcast` controls for multi-pane parallel sessions.
- **Entry modal (`src/ui/entry_modal.rs`):** Extend the `Type` switch to `>_ Command` | `▤ SSH` | `☁ AWS` with AWS Profile, Region, optional Working directory, dynamic `Commands` rows (`label` + `command` + `+ Add command`), execution mode toggle (`Sequential` vs. `Parallel`), conditional multi-pane options, and live `RUNS` preview.
- **Stopped card (`src/ui/stopped_card.rs`):** Display Profile, Region, Execution mode, and ordered commands.

### Phase C: Session Orchestration
- **Sequential execution (`src/session/mod.rs`):** Spawn one `TerminalWorker` PTY running ordered commands with `set -e` and `AWS_PROFILE`/`AWS_REGION` in `env`.
- **Parallel execution with optional pre-flight (`src/session/mod.rs`, `src/ui/shell.rs`):** Run optional `setup_commands` in a visible pre-flight pane (`Connecting`); on exit `0`, fan out into one `TerminalWorker` pane per command, reusing Splits/Tabs/Maximize, per-pane Reconnect/Close, `⌘1`–`⌘9`, and Broadcast mode.

### Phase D: Security, Process Cleanup & Verification
- Verify `killpg` teardown cleanly terminates nested `session-manager-plugin` / `aws` child processes on Stop, pane close, Stop all, and quit.
- Pass `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and unit/integration tests.

---

## Feature Plan: Envelope-Encrypted Config (`config.enc` + macOS Keychain)

### Design Summary
Protect the entire Shellbay configuration file at rest—including hostnames, commands, working directories, AWS profiles/regions, and environment variables—using **AES-256-GCM envelope encryption** backed by a 256-bit key stored in the **macOS Keychain**. Uses crates already cached in `Cargo.lock` (`ring`, `zeroize`, `security-framework`) so builds remain 100% offline.

- **Key storage:** Generate one random 256-bit Data Encryption Key (DEK) on first launch and store it in macOS Keychain under service `com.shellbay.app`, account `config-master-key-v1`, with `kSecAttrAccessibleWhenUnlockedThisDeviceOnly` (never synced to iCloud Keychain, inaccessible while the Mac is locked).
- **In-memory handling:** Cache the unwrapped key in a `Zeroizing<[u8; 32]>` buffer inside `ConfigStore` for the app's lifetime (avoiding repeated Keychain/Touch ID prompts on every save) and zeroize plaintext JSON buffers on drop.
- **File format (`~/Library/Application Support/Shellbay/config.enc`, mode `0600`):**
  - 8-byte header: `b"SHBY"` magic (4B) + format version `1` (1B) + cipher ID `1` = AES-256-GCM (1B) + reserved flags `0` (2B).
  - 12-byte fresh CSPRNG nonce (`ring::rand::SystemRandom`) generated on every atomic save.
  - AES-256-GCM ciphertext + 16-byte authentication tag, with the 8-byte header bound as **AAD** so header tampering fails decryption.

### Phase K1: AEAD Envelope & `KeyProvider` Abstraction
- Add `ring`, `zeroize`, and `#[cfg(target_os = "macos")] security-framework` to `Cargo.toml`.
- Implement `src/crypto.rs` with `seal_config(key, plaintext)` and `open_config(key, bytes)` using `AES_256_GCM` + 8-byte AAD header + fresh 96-bit nonce.
- Define a `KeyProvider` trait (`MacOsKeychainProvider` for runtime, `InMemoryKeyProvider` for deterministic unit tests without touching the user's Keychain).
- Unit tests: roundtrip, wrong-key rejection, tampered ciphertext/header rejection, and unique nonces across repeated saves.

### Phase K2: macOS Keychain Provider & Safe `config.json` → `config.enc` Migration
- Implement `src/keychain.rs` (`MacOsKeychainProvider` using `SecItemCopyMatching` / `SecItemAdd` with `kSecAttrAccessibleWhenUnlockedThisDeviceOnly`).
- Update `src/storage.rs` to read and atomically write `config.enc` (`0700` dir, `0600` file), auto-migrate an existing plaintext `config.json` (load → encrypt & atomically save `config.enc` → verify decrypt matches → zero-overwrite and delete `config.json`), and fail safe if `config.enc` exists while Keychain is locked or denied (never overwriting user data with an empty default).

### Phase K3: Unlock/Error UI, Optional Touch ID & Signing Readiness
- Update `src/ui/shell.rs` so a locked/denied Keychain surfaces a clean unlock/retry banner and disables `persist()` while locked so existing data cannot be clobbered.
- Add optional Touch ID / user-presence gating (`SecAccessControl` with `kSecAccessControlUserPresence`) and consistent code-signing identity support in `scripts/bundle.sh`.

### Phase K4: Security Verification & Release Bundle
- Add integration tests verifying `config.json` migration, `0600` permissions, zero plaintext leakage of hostnames/commands/env vars in `config.enc`, and fail-safe behavior when the key is unavailable.
- Pass `cargo fmt --check`, `cargo clippy --offline --all-targets -- -D warnings`, `cargo test --offline`, and `./scripts/bundle.sh`.

---

## Feature Plan: Per-Category Folders & Entry Duplication

### Design Summary
Organize entries inside each top-level sidebar category (**Commands**, **SSH Connections**, **AWS Sessions**) using collapsible single-level folders, and make duplicating an entry within its category and folder fast and discoverable.

### Phase F1: Data Model & Backward-Compatible Persistence
- **Folder types (`src/model/entry.rs`):** Add `EntryCategory` (`Command` | `Ssh` | `AwsSession`), `FolderId = String`, `Folder { id, name, category, collapsed }`, `generate_folder_id()`, and `Entry::category()`.
- **Entry folder reference (`src/model/entry.rs`):** Add `#[serde(default, skip_serializing_if = "Option::is_none")] pub folder_id: Option<FolderId>` to `Entry` so existing configs load without migration.
- **Config persistence (`src/storage.rs`):** Add `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub folders: Vec<Folder>` to `AppConfig` and a `sanitize_folders()` load helper that clears orphaned or cross-category `folder_id` values.
- **Smart duplicate naming (`src/model/entry.rs`):** Add `next_duplicate_name(base_name, existing_names)` to generate non-colliding names (`Name copy`, `Name copy 2`, …).
- **Unit tests:** Cover folder/entry serde roundtrip, legacy config backward compatibility, category-mismatch sanitization, and duplicate name generation.

### Phase F2: Sidebar Folder Tree & Folder Management
- **Category header controls (`src/ui/sidebar.rs`):** Add a subtle `+` new-folder button on hover next to each category count (`COMMANDS`, `SSH CONNECTIONS`, `AWS SESSIONS`).
- **Collapsible folder rows (`src/ui/sidebar.rs`):** Render each category's folders above ungrouped entries with a `▸`/`▾` chevron, folder icon, name, entry count, and an aggregate green/amber status dot when any child entry is running or connecting, with indented child rows underneath.
- **Filter behavior (`src/ui/sidebar.rs`):** Match both entry fields and folder names, auto-expand folders containing matches, and hide empty non-matching folders while filtering.
- **Folder context menu (`src/ui/shell.rs`):** Right-clicking a folder provides `New entry here`, `Rename...`, `Expand / Collapse`, and `Delete folder` (deletes only the folder and moves its entries back to the category root).

### Phase F3: Entry Assignment & Category-Scoped Duplication
- **Folder picker in modal (`src/ui/entry_modal.rs`):** Add a `Folder` selector scoped to the active `Type` tab (`None` + existing folders in that category + quick inline `+ New folder`). Switching `Type` resets `folder_id` to `None`.
- **Move between folders (`src/ui/shell.rs`):** Add a `Move to folder` section in the entry right-click context menu listing folders in the entry's category plus `Top level (no folder)`.
- **Enhanced duplication (`src/ui/shell.rs`, `src/ui/header.rs`, `src/ui/entry_modal.rs`):**
  - Update `duplicate_entry()` to preserve the entry's category and `folder_id`, insert the clone immediately after the original entry, use `next_duplicate_name()`, and expand the target folder if collapsed.
  - Expose Duplicate via the sidebar right-click context menu (`⧉ Duplicate`), a `Duplicate` action in the Edit modal footer (or header), and the `⌘D` keyboard shortcut for the selected entry.

### Phase F4: Verification & Polish
- Verify folder indentation, chevrons, context menus, and rename controls across Dark theme, Light theme, and the narrow slide-over drawer.
- Pass `cargo fmt --check`, `cargo clippy --offline --all-targets -- -D warnings`, `cargo test --offline`, and `cargo build --offline`.

---

## Feature Plan: Form Tab Navigation (`Tab` / `Shift+Tab`)

### Design Summary
Support standard macOS keyboard navigation (`Tab` forward, `Shift+Tab` backward, `Space`/`Enter` activation) across all modal forms in Shellbay—`EntryModal` (**Command**, **SSH**, and **AWS Session** tabs, including dynamic host/command rows and inline folder creation) and the **New / Rename Folder** modal—while keeping `Ctrl+Tab` reserved for terminal pane focus cycling.

### Phase T1: `TextInput` Focus & Tab Bubbling (`src/ui/text_input.rs`)
- **Clean Tab bubbling:** Ensure `TextInput::on_key_down` ignores `"tab"` (when `platform` and `control` are not held) without inserting a character or calling `cx.stop_propagation()`, allowing the enclosing modal form to handle `Tab` / `Shift+Tab` uniformly across both text inputs and non-text controls.
- **Focus reveal:** Add a small helper on `TextInput` (e.g., `focus_and_reveal(&mut self, window: &mut Window, cx: &mut Context<Self>)`) that focuses the input's `FocusHandle` and marks `scroll_cursor_into_view` so the caret is immediately visible on keyboard focus.
- **Tab-index helper & tests:** Add a pure `next_tab_index(current: Option<usize>, len: usize, reverse: bool) -> Option<usize>` helper with unit tests covering forward wrap-around, reverse wrap-around, unfocused initial entry, and empty lists.

### Phase T2: Dynamic Tab Order & Modal Key Handling (`src/ui/entry_modal.rs`)
- **Initial focus on open:** Track a `modal_focus_handle: FocusHandle` on `EntryModal` and auto-focus the `Name` field whenever `EntryModal` opens (`open_new_modal`, `open_new_entry_in`, `open_edit_modal`).
- **Category-aware `tab_order()`:** Build an ordered `Vec<FocusHandle>` matching the visible form controls top-to-bottom, left-to-right:
  - **Shared header:** `Name`, plus inline `New folder name` when `creating_folder` is active.
  - **Command tab:** `Command` → `Working directory` → `Environment` → `Restart on exit` checkbox.
  - **SSH tab:** Each host row (`user` → `host` → `port`) in order → `Identity file` → `Extra ssh options` → (when multi-host) `Broadcast on start` checkbox.
  - **AWS Session tab:** `AWS Profile` → `Region` → `Working directory` → `Pre-flight setup commands` → each command row (`label` → `command`) in order → (when parallel multi-pane) `Broadcast on start` checkbox.
  - **Footer:** `Cancel` → `Add entry` / `Save changes`.
- **Modal `on_key_down`:** Handle `Tab` / `Shift+Tab` on the modal container to move focus to the next/previous handle in `tab_order()` with wrap-around, and stop propagation so keys never leak to underlying terminals.
- **Auto-scroll into view:** When tabbing to a control inside `modal-body-scroll`, adjust `body_scroll` if needed so the newly focused field stays visible above the footer.

### Phase T3: Focusable Checkboxes, Buttons & Folder Modal (`src/ui/entry_modal.rs`, `src/ui/shell.rs`)
- **Focusable non-text controls:** Give checkboxes (`Restart on exit`, `Broadcast on start`) and modal footer buttons (`Cancel`, `Add entry` / `Save changes`) dedicated `FocusHandle`s with clear Dark/Light theme focus rings (`theme.accent_green_border`) and `Space` / `Enter` activation.
- **Create / Rename Folder modal (`src/ui/shell.rs`):** Add `FocusHandle`s for `Cancel` and `Create folder` / `Save` buttons alongside the folder name `TextInput`, wiring `Tab` / `Shift+Tab` cycling and `Enter` / `Space` activation on focused buttons.
- **Shortcut isolation:** Confirm `Ctrl+Tab` / `Ctrl+Shift+Tab` continues cycling terminal panes when no modal is open, and is blocked while `EntryModal` or `FolderModal` is open.

### Phase T4: Verification & Polish
- Add unit tests for tab-order traversal across Command, single-host SSH, multi-host SSH, Sequential AWS, Parallel AWS, and inline folder creation states.
- Verify focus ring contrast in both Dark and Light themes and confirm `Tab` / `Shift+Tab` works smoothly after adding or removing dynamic SSH host or AWS command rows.
- Pass `cargo fmt --check`, `cargo clippy --offline --all-targets -- -D warnings`, `cargo test --offline`, and `cargo build --offline`.
