# Changelog

All notable changes to this project will be documented in this file.

## [2.0.4] - 2026-12-30

### Security & Privacy
- **Local IPC Authentication & Isolation**: Removed the unauthenticated `127.0.0.1` TCP listener on Unix (using only a `0600` Unix socket inside a verified `0700` user-owned directory, never world-writable `/tmp`); added per-user shared-token authentication for Windows localhost TCP IPC; added defense-in-depth privacy stripping inside the daemon.
- **Secret Redaction Overhaul**: Switched `redact_sensitive_text` to a quote-aware shell tokenizer; fixed `X-API-Key: secret` / `Password: value` leaks (`:`/`=` triggers next-token redaction); added attached short flags (`-pSecret`, `-uUser:Pass`, `-aPass`, `-bCookie`), `--passphrase`, generic `scheme://user:pass@host` URLs (including inside `DATABASE_URL=...`), JWT (`eyJ...`) detection, embedded secret prefixes, and `scp user@host:/path`.
- **Path Privacy Overhaul**: Expanded `~/` and `$HOME/` on both pattern and target paths; lexically normalized `.`/`..`; checked all path & `Cwd` arguments (including `run_command` `Cwd` and fallback/MCP tools); handled glued shell operators (`cat<.env`, `.env|head`, `-v /app/.env:/cfg`, `@.env`), relative globs (`work/*`), and segment matching (`.ssh`, `secrets/app.rs`); enforced `Strict` mode overriding `show_model` even on `Idle`; failed closed to `Strict` in hooks if `config.toml` has a syntax error.
- **Atomic Exclusive Temp Files**: Hardened `atomic_write` with unique `create_new(true)` (`O_EXCL`) temp files and `0600` permissions on `config.toml`.
- **Streaming Hook Deserialization**: Hook stdin now streams via a lightweight typed `serde::Deserialize` struct so multi-megabyte `write_file` contents are skipped in O(1) memory without truncation.

### Fixed (Daemon, Protocol & Cross-Platform)
- **Discord RPC Error Storm**: Separated `DiscordIpcError::RpcRejected` from `Transport` errors so a rejected payload never triggers a 4x/sec reconnect loop.
- **Graceful `SIGTERM` / `SIGHUP`**: Enabled `ctrlc` `termination` feature so `systemd` and `launchd` stops run graceful `clear_presence()` and socket cleanup.
- **Discord IPC Protocol**: Enforced UTF-8 byte + UTF-16 code unit limits (32B button labels, 128B text fields, 256B image keys), omitted `"activity"` key on clear, matched `SET_ACTIVITY` response `nonce`, required `DISPATCH`/`READY` on handshake, and added non-blocking `poll_connection()` to detect Discord restarts even while `Idle` or in `Strict` mode.
- **Daemon State Machine**: Properly tracked `presence_active` for `clear_on_antigravity_exit = false`, sent IPC control replies before blocking Discord I/O, joined `LocalIpcServer` threads on drop before `clear_presence()`, preserved `--client-id` across reloads, ignored tiny backward NTP steps, and reset stale pre-pause/pre-sleep activity to `Idle`.
- **Static Linux Releases**: Switched Linux release targets to static `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl` (fixes `GLIBC_2.39` incompatibility on Ubuntu 22.04 / Debian 12 / RHEL 9 / Alpine), locked Cargo builds in CI/Release, and fixed `workflow_dispatch` tag checkout.
- **Windows**: Encoded `launch-daemon.vbs` as UTF-16 LE with BOM and launched via `wscript.exe //B //Nologo` (fixes Cyrillic/Unicode usernames & login popups); hardened `install.ps1` (scoped `& { ... }` for `irm | iex`, `REG_EXPAND_SZ` `Path` preservation, `$LASTEXITCODE` checks, `$PSScriptRoot` verification).
- **macOS**: Fixed `launchctl` lifecycle (`enable` + `bootout` + retry `bootstrap`, dropped destructive `unload -w`), switched process monitoring to `ps -Ao pid=,comm=`, and used `SuccessfulExit=false` `KeepAlive` (plus `Restart=on-failure` on systemd).
- **Linux**: Scoped self-process exclusion to executable identity only (opening this repo in Antigravity no longer hides Antigravity), stripped ` (deleted)` exe suffixes, added `node`/`electron*` and standard install paths, honored `$XDG_CONFIG_HOME` in systemd unit path, and fixed `install.sh` `--from-source` arg parsing + atomic binary swap.
- **CLI Safety**: Strict config loading on mutating commands (never wipes corrupt `config.toml`), hardened `parse_duration_secs`, added `uninstall --hooks-path`, `config set small-icon.*` / `texts.*`, and improved `doctor` + `app-setup`.

## [2.0.3] - 2026-12-30

### Fixed
- **IPC Race Condition**: Recorded the bound Unix socket `(dev, ino)` in `LocalIpcServer` and verify inode ownership before unlinking on drop, preventing a shutting-down daemon from accidentally deleting a replacement daemon's live socket; `--replace` now waits cleanly up to 3s for the previous daemon to exit.
- **CPU / Reconnect Loop**: Prevented the 250 ms debounce flush loop from repeatedly attempting Discord IPC reconnects when Discord is closed; reconnect attempts now stay strictly throttled to every 5 seconds.
- **Daemon Crash Prevention & Sleep**: Replaced `Instant` timed-pause math with overflow-safe wall-clock timestamps (`SystemTime`) so huge durations can never panic the daemon and timed pauses expire accurately across system sleep.
- **Privacy Bypass**: Fixed `is_ignored_path` to strip quotes/shell punctuation (`"`, `'`, `;`, `` ` ``) and inspect `flag=path` values (e.g., `--env-file=.env`), and tokenize `toolSummary` in `run_command` so quoted or embedded sensitive paths are always redacted.
- **Config & Hooks Safety**: Write `config.toml` and `hooks.json` atomically via temp-file rename; refuse to silently overwrite a syntactically invalid `hooks.json`; keep the previous valid config when `config.toml` has a temporary edit syntax error.
- **CLI & Discord Payload Validation**: Rejected `pause 0`, durations over 365 days, `ipc-port 0`, non-numeric `client-id`, and Discord buttons exceeding 32-char labels or 512-byte URLs; capped hook stdin reads at 4 MB; supported `--event=<EVENT>` on the hook fast path.

## [2.0.2] - 2026-12-30

### Fixed
- **Windows**: Replaced `tasklist.exe` subprocess polling with native Win32 `CreateToolhelp32Snapshot` (`Process32FirstW`/`Process32NextW`) for zero-subprocess, Unicode-safe process detection.
- **Windows**: Use a silent `wscript.exe` VBScript launcher (`launch-daemon.vbs`) for autostart and `Stdio::null()` for detached spawning so Windows never flashes or keeps a black console window open.
- **Windows**: Combine Discord IPC header + payload into a single atomic buffer write, add `ERROR_PIPE_BUSY` retry on named pipes, and verify pipe reachability in `doctor` instead of listing all 10 candidate pipes blindly.
- **Windows**: Enable TLS 1.2 in `install.ps1` for Windows PowerShell 5.1, force-stop locked `.exe` instances during upgrades, and isolate Cargo fallback into a temp root.
- **macOS**: Fixed `current_uid()` using POSIX `getuid()` (previously returned `None` because macOS has no `/proc`).
- **macOS**: Fixed `ps` output parsing when app paths contain spaces (e.g. `/Applications/Google Antigravity.app/Contents/MacOS/Antigravity`) and added helper process detection.
- **macOS**: Use deterministic per-user `/tmp/antigravity_discord_rpc_<uid>.sock` so LaunchAgent, GUI apps, and terminal shells share the same Unix socket even when `$TMPDIR` differs.
- **macOS**: Upgraded `launchd` service management to modern `launchctl bootout` / `bootstrap` / `kickstart` with legacy `unload` / `load` fallback.
- **Linux**: Added Flatpak/Snap Discord IPC paths for Equibop, Legcord, and Snap Discord PTB; added AppImage process detection; escape `%` in systemd unit files; check `/run/systemd/system` before writing systemd units; added `wget` fallback in `install.sh`.
- **All platforms**: Pass `--replace` from OS autostart services (`systemd` / `launchd` / Windows Run) so upgrading or enabling the service cleanly replaces any manually started daemon.
- **CI/Release**: Consolidated macOS `arm64` + `x86_64` builds into a single runner job to cut macOS release queue time in half.

## [2.0.1] - 2026-12-30

### Fixed
- **Privacy / Security**: Run full secret redaction (tokens, passwords, credentialed URLs, SSH hosts) on `toolSummary` as well as raw shell commands in `detailed` mode, and redact space-separated `token <value>` arguments.
- **Privacy**: Fix `ignore_paths` directory prefix matching so `~/work` matches `~/work/app.rs` without falsely matching `~/workshop/app.rs`.
- **Privacy**: Fall back to localized generic details in `detailed` mode when a tool event has no filename, command summary, or role.
- **IPC Stability**: Add 500 ms client read/write timeouts and a 64 KB line cap on local IPC sockets so a stalled or malformed local client can never deadlock the listener thread.
- **Daemon Reliability**: Detect system sleep/suspend using wall-clock (`SystemTime`) jumps rather than monotonic `Instant` (which pauses during suspend on Linux/macOS).
- **Daemon Reliability**: Prevent duplicate competing daemon instances on startup (added `daemon --replace` to explicitly hand over).
- **Discord IPC**: Immediately attempt one reconnect + retry when `SET_ACTIVITY` fails on a stale socket after a Discord restart.
- **Config Persistence**: Avoid baking temporary environment variable overrides into `config.toml` when updating settings via CLI or live IPC.
- **Installers**: Fix Linux `ETXTBSY` when upgrading a running daemon via `./install.sh --from-source`, honor custom `ANTIGRAVITY_RPC_INSTALL_DIR` in the Cargo fallback, stop running `antigravity-rpc.exe` before replacing on Windows in `install.ps1`, handle empty Windows User `PATH`, avoid double systemd restart, and XML-escape macOS LaunchAgent plist paths.
- **Logging**: Omit redundant UTC timestamps when running under `systemd`/`journald`.

### Documentation
- Rewrote `README.md` in English and added full Russian documentation in `README.ru.md`.

## [2.0.0] - 2026-12-30

### Added
- Full rewrite in Rust as a single ~1.2 MB binary (`antigravity-rpc`) with ~1–2 ms hook execution and ~3 MB RAM daemon footprint.
- One-line CLI installers (`install.sh`, `install.ps1`) and full CLI management (`install`, `uninstall`, `status`, `doctor`, `privacy`, `pause`, `resume`, `config`, `app-setup`, `test`, `reload`, `restart`, `stop`).
- Multi-tier privacy modes (`strict`, `balanced`, `detailed`), granular privacy overrides, and `ignore_paths` glob matching.
- Hot-reloadable `config.toml`, built-in `ru`/`en` localization, configurable timer modes (`session`/`task`/`off`), custom Discord App branding, and optional RPC buttons.
- Support for Flatpak Discord, Snap Discord, Vesktop, and ArmCord on Linux alongside macOS and Windows Named Pipes.
- Debouncing, deduplication, and internal Antigravity tool filtering (`update_focus`, `update_steps`, etc.).
- GitHub Actions CI (`ci.yml`) and cross-platform Release (`release.yml`) workflows.

## [1.0.0] - 2026-10-26

### Added
- Initial Python release of Antigravity Discord Rich Presence integration.
