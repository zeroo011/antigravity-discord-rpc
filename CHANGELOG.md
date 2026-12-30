# Changelog

All notable changes to this project will be documented in this file.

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
