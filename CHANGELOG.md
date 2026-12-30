# Changelog

All notable changes to this project will be documented in this file.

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
