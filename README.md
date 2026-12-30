<div align="center">

# Antigravity Discord Rich Presence (RPC)

**Fast, privacy-first Discord Rich Presence integration for Google Antigravity (Desktop, IDE & CLI)**

[![CI](https://github.com/zeroo011/antigravity-discord-rpc/actions/workflows/ci.yml/badge.svg)](https://github.com/zeroo011/antigravity-discord-rpc/actions/workflows/ci.yml)
[![Release](https://github.com/zeroo011/antigravity-discord-rpc/actions/workflows/release.yml/badge.svg)](https://github.com/zeroo011/antigravity-discord-rpc/releases)
[![Platform](https://img.shields.io/badge/Platform-Linux%20%7C%20macOS%20%7C%20Windows-blue.svg)](https://github.com/zeroo011/antigravity-discord-rpc/releases)
[![Rust](https://img.shields.io/badge/Written%20in-Rust-orange.svg)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

**English** | [Русский](README.ru.md)

</div>

---

Show your live **Google Antigravity** AI coding status in your Discord profile without leaking filenames, project names, secrets, or what your agent is working on.

Written in **Rust** as a single ~1.2 MB standalone binary with zero runtime dependencies (no Python required). Hooks execute in **~1–2 ms**, and the background daemon uses **~3 MB RAM**.

## Features

- **One-command CLI installer & service manager**: automatically installs Antigravity hooks, generates `config.toml`, and configures autostart (`systemd` on Linux, `launchd` on macOS, `HKCU\...\Run` on Windows).
- **Privacy-first by default** (live-switchable without restarting the daemon):
  - `strict` — neutral status only (*"Working in Antigravity"*); hides files, commands, tools, and activity switching.
  - `balanced` *(default)* — shows only the high-level activity category (*"Vibecoding"*, *"Editing code"*, *"Running command"*, *"Exploring codebase"*, *"Testing in browser"*); completely hides filenames, command summaries, topics, and subagent roles.
  - `detailed` — shows basenames (no directory paths) and redacted commands while stripping tokens, passwords, credentialed URLs, SSH hosts, and respecting `ignore_paths` (`.env*`, `*secret*`, `*.key`, etc.).
- **Incognito / Pause mode**: run `antigravity-rpc pause 1h` to immediately clear your Discord status and auto-resume after the timer expires.
- **Smart, low-overhead daemon**:
  - Debouncing and deduplication to avoid spamming Discord IPC.
  - Filters out noisy internal Antigravity bookkeeping tools (`update_focus`, `update_steps`, etc.).
  - Supports native Discord, **Flatpak Discord**, **Snap Discord**, **Vesktop**, and **ArmCord** on Linux, plus macOS and Windows Named Pipes.
  - Auto-clears presence when Antigravity exits, recovers cleanly from system sleep/suspend and Discord restarts, and prevents duplicate daemon instances.
  - Hot-reloads `config.toml` automatically whenever you edit it.
- **Customizable branding & localization**: built-in `en` / `ru` status presets, custom status templates, configurable timer modes (`session` / `task` / `off`), custom Discord Application `client_id`, art assets / direct image URLs, and optional RPC buttons.

---

## Quick Install

### Linux / macOS

```bash
curl -fsSL https://raw.githubusercontent.com/zeroo011/antigravity-discord-rpc/main/install.sh | bash -s -- --lang en
```

*(Omit `--lang en` for Russian defaults, or pass `--privacy strict` for maximum stealth.)*

### Windows (PowerShell)

```powershell
irm https://raw.githubusercontent.com/zeroo011/antigravity-discord-rpc/main/install.ps1 | iex
```

Switch status texts to English anytime after install:

```powershell
antigravity-rpc config set lang en
```

### Build from Source (Cargo)

```bash
git clone https://github.com/zeroo011/antigravity-discord-rpc.git
cd antigravity-discord-rpc
./install.sh --from-source --lang en
```

---

## CLI Usage

```bash
# Inspect live daemon state or run full diagnostics
antigravity-rpc status
antigravity-rpc doctor

# Switch privacy mode on the fly (updates Discord immediately)
antigravity-rpc privacy strict      # hide everything (neutral status only)
antigravity-rpc privacy balanced    # activity category only (default)
antigravity-rpc privacy detailed    # sanitized filenames & commands

# Temporarily hide status (incognito)
antigravity-rpc pause               # pause indefinitely
antigravity-rpc pause 1h30m         # auto-resume after 1h 30m
antigravity-rpc resume

# Manage configuration (live daemon reloads automatically)
antigravity-rpc config show
antigravity-rpc config path
antigravity-rpc config set lang en
antigravity-rpc config set timer task            # session | task | off
antigravity-rpc config set idle-timeout 60       # seconds before switching to Idle
antigravity-rpc config set show-model true       # true | false | auto
antigravity-rpc config ignore-add "~/work/*"     # always redact matching paths

# Send a 5-second test status to verify Discord IPC
antigravity-rpc test

# Uninstall background service & hooks (preserves all other Antigravity hooks)
antigravity-rpc uninstall
antigravity-rpc uninstall --purge                # also delete config.toml
```

---

## Custom Discord App Branding & Icons

By default, a public fallback `client_id` is used so Rich Presence works out of the box (Discord may display a third-party app name until you link your own). To display **Antigravity** with your own icon and status badges, run:

```bash
antigravity-rpc app-setup
```

After creating an application in the [Discord Developer Portal](https://discord.com/developers/applications), apply your Application ID with one command (the daemon reconnects automatically):

```bash
antigravity-rpc config set client-id YOUR_APPLICATION_ID
antigravity-rpc config set large-image antigravity_logo
antigravity-rpc config set large-text "Google Antigravity"
```

> Tip: Discord RPC also supports direct HTTPS image URLs for `large_image` and small icons, plus up to 2 clickable buttons via `antigravity-rpc config button-add "Label" "https://..."`.

---

## Privacy Levels

| Level | Shown in Discord | Filenames | Commands / `toolSummary` | Task Topic |
| :--- | :--- | :---: | :---: | :---: |
| `strict` | Neutral status only (*"Working in Antigravity"*) | Hidden | Hidden | Hidden |
| `balanced` *(default)* | Activity category (*"Editing code"*, *"Running command"*, etc.) | Hidden | Hidden | Hidden |
| `detailed` | Category + basename (no full path) or redacted command | Shown* | Shown* | Limited |

*\*Files or commands matching `privacy.ignore_paths` (`.env*`, `*secret*`, `*credential*`, `*.pem`, `*.key`, etc.) are always redacted even in `detailed` mode.*

See [config.example.toml](config.example.toml) for all configuration options, including granular flags (`show_filename`, `show_command_summary`, `show_tool_name`, `show_subagent_role`, `show_model`) and custom text overrides.

---

## Architecture

```text
Google Antigravity (Hooks: SessionStart / PreInvocation / PreToolUse / Stop)
          │
          ▼ (~1–2 ms native Rust fast path, streaming JSON)
antigravity-rpc hook   ──► ignores noisy UI tools + strips sensitive fields
          │
          ▼ Local IPC (0700/0600 Unix Socket on Linux/macOS; token-auth TCP on Windows)
antigravity-rpc daemon ──► debounce, dedup, config hot-reload, process monitor
          │
          ▼ Discord IPC (native / Flatpak / Snap / Vesktop / Equibop / Legcord / Named Pipe)
Discord Desktop
```

---

## Development

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
```

Pushing a version tag (`v*`) triggers [release.yml](.github/workflows/release.yml) to build and publish archives for Linux (`x86_64`, `aarch64`), macOS (`arm64`, `x86_64`), and Windows (`x86_64`) along with `SHA256SUMS.txt`.

See [CHANGELOG.md](CHANGELOG.md) for release history.

## License

[MIT](LICENSE)
