use antigravity_rpc::config::{
    config_path, parse_duration_secs, Config, DiscordButton, Language, PrivacyLevel, TimerMode,
};
use antigravity_rpc::daemon::RpcDaemon;
use antigravity_rpc::hook::run_hook;
use antigravity_rpc::installer::{
    current_exe_str, default_hooks_path, install_hooks, install_service, print_app_setup_guide,
    print_doctor, restart_service, uninstall_hooks, uninstall_service,
};
use antigravity_rpc::ipc_channel::{send_control, IpcRequest, IpcResponse};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(
    name = "antigravity-rpc",
    version,
    about = "Fast, privacy-first Discord Rich Presence for Google Antigravity"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run the background Discord RPC daemon (foreground process)
    Daemon {
        /// Override Discord Application Client ID
        #[arg(long)]
        client_id: Option<String>,
        /// Enable verbose debug logging
        #[arg(long)]
        debug: bool,
        /// Stop an already-running daemon instance before starting
        #[arg(long)]
        replace: bool,
    },

    /// Internal fast hook entrypoint called by Antigravity hooks.json
    Hook {
        /// Hook event name (SessionStart, PreInvocation, PreToolUse, Stop)
        #[arg(long)]
        event: String,
    },

    /// Install hooks, create config, and enable background autostart service
    Install {
        /// Set initial privacy level (strict, balanced, detailed)
        #[arg(long)]
        privacy: Option<PrivacyLevel>,
        /// Set status language (ru, en)
        #[arg(long)]
        lang: Option<Language>,
        /// Set custom Discord Application Client ID
        #[arg(long)]
        client_id: Option<String>,
        /// Install hooks into current project .agents/hooks.json instead of global ~/.gemini/config/hooks.json
        #[arg(long)]
        workspace: bool,
        /// Custom target hooks.json path
        #[arg(long)]
        hooks_path: Option<PathBuf>,
        /// Skip OS background service registration (systemd / launchd / Windows Run)
        #[arg(long)]
        no_service: bool,
    },

    /// Remove background service and Antigravity hooks cleanly
    Uninstall {
        /// Remove hooks from current project .agents/hooks.json
        #[arg(long)]
        workspace: bool,
        /// Also delete config.toml
        #[arg(long)]
        purge: bool,
    },

    /// Show live daemon status, privacy level, and Discord connection
    Status,

    /// Run full diagnostics (config, hooks, Discord IPC, Antigravity process, daemon)
    Doctor,

    /// View or change privacy mode (strict | balanced | detailed) with live reload
    Privacy {
        /// New privacy level (omit to view current settings)
        level: Option<PrivacyLevel>,
    },

    /// Pause Discord presence (clears status immediately). Optional duration like 30m, 1h, 90s
    Pause {
        /// Optional duration (e.g. 30m, 1h, 1h30m, 90s). Omit to pause indefinitely.
        duration: Option<String>,
    },

    /// Resume Discord presence after pausing
    Resume,

    /// View or modify configuration in config.toml (auto-reloads live daemon)
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },

    /// Show instructions for setting up your own Discord App & custom icons
    AppSetup,

    /// Send a single test presence to Discord for 5 seconds
    Test {
        /// Override Discord Application Client ID
        #[arg(long)]
        client_id: Option<String>,
    },

    /// Tell the running daemon to reload config.toml immediately
    Reload,

    /// Restart the background OS service
    Restart,

    /// Gracefully stop the running daemon
    Stop,
}

#[derive(Subcommand, Debug)]
enum ConfigAction {
    /// Print current effective configuration as TOML
    Show,
    /// Print path to config.toml
    Path,
    /// Create config.toml with defaults (if missing, or overwrite with --force)
    Init {
        #[arg(long)]
        force: bool,
    },
    /// Set a configuration key (e.g. client-id, privacy, lang, timer, idle-timeout, show-filename)
    Set { key: String, value: String },
    /// Add a path/file glob to privacy.ignore_paths (e.g. "~/work/*", "*.secret")
    IgnoreAdd { pattern: String },
    /// Remove a pattern from privacy.ignore_paths
    IgnoreRm { pattern: String },
    /// Add a Discord RPC button (max 2)
    ButtonAdd { label: String, url: String },
    /// Remove all Discord RPC buttons
    ButtonClear,
}

fn parse_optional_bool(val: &str) -> Result<Option<bool>, String> {
    match val.trim().to_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(Some(true)),
        "false" | "0" | "no" | "off" => Ok(Some(false)),
        "auto" | "inherit" | "default" | "none" => Ok(None),
        other => Err(format!(
            "Invalid boolean '{}'. Expected: true, false, or auto",
            other
        )),
    }
}

fn parse_bool(val: &str) -> Result<bool, String> {
    match val.trim().to_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        other => Err(format!(
            "Invalid boolean '{}'. Expected: true or false",
            other
        )),
    }
}

fn notify_daemon_reload(port: u16) {
    if let Ok(IpcResponse::Ok { .. }) = send_control(&IpcRequest::ReloadConfig, port) {
        println!("Live daemon notified and reloaded.");
    }
}

fn handle_config_set(key: &str, value: &str) -> Result<(), String> {
    let mut cfg = Config::load_file_or_default();
    let old_port = cfg.behavior.ipc_port;
    let mut port_changed = false;

    match key.trim().to_lowercase().as_str() {
        "client-id" | "client_id" | "discord.client_id" => {
            let trimmed = value.trim();
            if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_digit()) {
                return Err(
                    "client-id must be a numeric Discord Application ID (e.g. 1234567890123456789)"
                        .to_string(),
                );
            }
            cfg.discord.client_id = trimmed.to_string();
        }
        "large-image" | "large_image" | "discord.large_image" => {
            cfg.discord.large_image = value.trim().to_string();
        }
        "large-text" | "large_text" | "discord.large_text" => {
            cfg.discord.large_text = value.trim().to_string();
        }
        "privacy" | "privacy.level" => {
            cfg.privacy.level = value.parse::<PrivacyLevel>()?;
        }
        "show-filename" | "show_filename" | "privacy.show_filename" => {
            cfg.privacy.show_filename = parse_optional_bool(value)?;
        }
        "show-command" | "show_command_summary" | "privacy.show_command_summary" => {
            cfg.privacy.show_command_summary = parse_optional_bool(value)?;
        }
        "show-tool" | "show_tool_name" | "privacy.show_tool_name" => {
            cfg.privacy.show_tool_name = parse_optional_bool(value)?;
        }
        "show-subagent" | "show_subagent_role" | "privacy.show_subagent_role" => {
            cfg.privacy.show_subagent_role = parse_optional_bool(value)?;
        }
        "show-model" | "show_model" | "privacy.show_model" => {
            cfg.privacy.show_model = parse_optional_bool(value)?;
        }
        "stealth-state" | "privacy.stealth_state" => {
            cfg.privacy.stealth_state = if value.trim().is_empty() || value == "default" {
                None
            } else {
                Some(value.to_string())
            };
        }
        "stealth-details" | "privacy.stealth_details" => {
            cfg.privacy.stealth_details = if value.trim().is_empty() || value == "default" {
                None
            } else {
                Some(value.to_string())
            };
        }
        "lang" | "language" | "behavior.language" => {
            cfg.behavior.language = value.parse::<Language>()?;
        }
        "timer" | "timer-mode" | "behavior.timer_mode" => {
            cfg.behavior.timer_mode = value.parse::<TimerMode>()?;
        }
        "idle-timeout" | "idle_timeout_secs" | "behavior.idle_timeout_secs" => {
            cfg.behavior.idle_timeout_secs = value
                .trim()
                .parse::<u64>()
                .map_err(|_| "idle-timeout must be a positive integer (seconds)".to_string())?;
        }
        "debounce-ms" | "debounce_ms" | "behavior.debounce_ms" => {
            cfg.behavior.debounce_ms = value
                .trim()
                .parse::<u64>()
                .map_err(|_| "debounce-ms must be an integer (milliseconds)".to_string())?;
        }
        "clear-on-exit" | "clear_on_antigravity_exit" => {
            cfg.behavior.clear_on_antigravity_exit = parse_bool(value)?;
        }
        "ipc-port" | "ipc_port" => {
            let parsed = value
                .trim()
                .parse::<u16>()
                .map_err(|_| "ipc-port must be a valid port (1..65535)".to_string())?;
            if parsed == 0 {
                return Err("ipc-port must be a valid port (1..65535)".to_string());
            }
            port_changed = parsed != old_port;
            cfg.behavior.ipc_port = parsed;
        }
        other => {
            return Err(format!(
                "Unknown config key '{}'. Supported keys:\n  \
                 client-id, large-image, large-text, privacy, show-filename, show-command,\n  \
                 show-tool, show-subagent, show-model, stealth-state, stealth-details,\n  \
                 lang, timer, idle-timeout, debounce-ms, clear-on-exit, ipc-port",
                other
            ));
        }
    }

    let saved = cfg.save()?;
    println!("Updated '{}' = '{}' in {}", key, value, saved.display());
    if port_changed {
        println!("Note: Run `antigravity-rpc restart` for the new ipc-port to take effect.");
    } else {
        notify_daemon_reload(old_port);
    }
    Ok(())
}

fn main() -> ExitCode {
    // Ultra-fast path for hook invocations: avoids full clap overhead if invoked as `antigravity-rpc hook --event X`
    // and maintains compatibility with legacy `--hook --event X` / `--event=X` invocations.
    let raw_args: Vec<String> = std::env::args().collect();
    if raw_args.len() >= 3 && (raw_args[1] == "hook" || raw_args[1] == "--hook") {
        if raw_args.len() >= 4 && raw_args[2] == "--event" {
            run_hook(&raw_args[3]);
            return ExitCode::SUCCESS;
        }
        if let Some(ev) = raw_args[2].strip_prefix("--event=") {
            if !ev.is_empty() {
                run_hook(ev);
                return ExitCode::SUCCESS;
            }
        }
    }

    match run_cli() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {}", e);
            ExitCode::FAILURE
        }
    }
}

fn run_cli() -> Result<(), String> {
    let cli = Cli::parse();
    match cli.command {
        None => {
            // Default action if run with no arguments: start daemon (preserves v1 ergonomics)
            let cfg = Config::load();
            let mut daemon = RpcDaemon::new(cfg, false);
            daemon.run(false)
        }
        Some(Commands::Daemon {
            client_id,
            debug,
            replace,
        }) => {
            let mut cfg = Config::load();
            if let Some(id) = client_id {
                let trimmed = id.trim();
                if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_digit()) {
                    return Err(
                        "client-id must be a numeric Discord Application ID (e.g. 1234567890123456789)"
                            .to_string(),
                    );
                }
                cfg.discord.client_id = trimmed.to_string();
            }
            let mut daemon = RpcDaemon::new(cfg, debug);
            daemon.run(replace)
        }
        Some(Commands::Hook { event }) => {
            run_hook(&event);
            Ok(())
        }
        Some(Commands::Install {
            privacy,
            lang,
            client_id,
            workspace,
            hooks_path,
            no_service,
        }) => {
            let mut cfg = Config::load_file_or_default();
            if let Some(p) = privacy {
                cfg.privacy.level = p;
            }
            if let Some(l) = lang {
                cfg.behavior.language = l;
            }
            if let Some(id) = client_id {
                let trimmed = id.trim();
                if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_digit()) {
                    return Err(
                        "client-id must be a numeric Discord Application ID (e.g. 1234567890123456789)"
                            .to_string(),
                    );
                }
                cfg.discord.client_id = trimmed.to_string();
            }

            let saved_cfg = cfg.save()?;
            println!("[OK] Config ready:   {}", saved_cfg.display());

            let bin_path = current_exe_str()?;
            let target_hooks = hooks_path.unwrap_or_else(|| default_hooks_path(!workspace));
            install_hooks(&target_hooks, &bin_path)?;
            println!("[OK] Hooks installed: {}", target_hooks.display());

            if !no_service {
                let svc_msg = install_service(&bin_path)?;
                println!("[OK] {}", svc_msg);
            } else {
                println!("[--] Skipped background service installation (--no-service).");
            }

            println!();
            println!(
                "Setup complete! Privacy mode: '{}' | Language: '{}'",
                cfg.privacy.level, cfg.behavior.language
            );
            println!("Useful commands:");
            println!("  antigravity-rpc status            # Check live daemon status");
            println!("  antigravity-rpc privacy strict    # Hide all activity details");
            println!("  antigravity-rpc pause 1h          # Temporarily clear status");
            println!("  antigravity-rpc app-setup         # Set up custom Discord App branding");
            Ok(())
        }
        Some(Commands::Uninstall { workspace, purge }) => {
            let svc_msg = uninstall_service()?;
            println!("[OK] {}", svc_msg);

            let target_hooks = default_hooks_path(!workspace);
            match uninstall_hooks(&target_hooks)? {
                true => println!("[OK] Removed hooks from {}", target_hooks.display()),
                false => println!("[--] No hooks entry found in {}", target_hooks.display()),
            }

            if purge {
                let cfg_p = config_path();
                if cfg_p.exists() {
                    std::fs::remove_file(&cfg_p)
                        .map_err(|e| format!("Failed to remove config: {}", e))?;
                    println!("[OK] Deleted config {}", cfg_p.display());
                }
            }
            Ok(())
        }
        Some(Commands::Status) => {
            let cfg = Config::load();
            match send_control(&IpcRequest::GetStatus, cfg.behavior.ipc_port) {
                Ok(IpcResponse::Status { data }) => {
                    println!("Antigravity Discord RPC v{}", data.version);
                    println!("  PID:          {}", data.pid);
                    println!("  Uptime:       {}s", data.uptime_secs);
                    println!(
                        "  Discord:      {}",
                        if data.discord_connected {
                            format!(
                                "connected ({})",
                                data.discord_endpoint.as_deref().unwrap_or("ipc")
                            )
                        } else {
                            "disconnected".to_string()
                        }
                    );
                    println!(
                        "  Antigravity:  {}",
                        if data.antigravity_running {
                            "running"
                        } else {
                            "not running"
                        }
                    );
                    println!("  Privacy:      {}", data.privacy_level);
                    println!("  Client ID:    {}", data.client_id);
                    if data.paused {
                        match data.pause_remaining_secs {
                            Some(s) => println!("  Paused:       yes ({}s remaining)", s),
                            None => println!("  Paused:       yes (indefinite)"),
                        }
                    } else {
                        println!(
                            "  Status:       {} | {}",
                            data.current_state,
                            data.current_details.as_deref().unwrap_or("-")
                        );
                    }
                    Ok(())
                }
                Ok(IpcResponse::Error { message }) => Err(message),
                Ok(_) => Err("Unexpected response from daemon".to_string()),
                Err(e) => Err(format!(
                    "Daemon does not appear to be running ({}). Start it with `antigravity-rpc install` or `antigravity-rpc daemon`.",
                    e
                )),
            }
        }
        Some(Commands::Doctor) => {
            print_doctor();
            Ok(())
        }
        Some(Commands::Privacy { level }) => {
            let cfg = Config::load();
            match level {
                None => {
                    println!("Privacy level:        {}", cfg.privacy.level);
                    println!("  show_filename:      {:?}", cfg.privacy.show_filename);
                    println!(
                        "  show_command:       {:?}",
                        cfg.privacy.show_command_summary
                    );
                    println!("  show_tool_name:     {:?}", cfg.privacy.show_tool_name);
                    println!("  show_subagent_role: {:?}", cfg.privacy.show_subagent_role);
                    println!("  show_model:         {:?}", cfg.privacy.show_model);
                    println!("  ignore_paths:       {:?}", cfg.privacy.ignore_paths);
                    println!();
                    println!("Available levels:");
                    println!("  strict    — hides everything (neutral status only)");
                    println!("  balanced  — shows activity type, hides filenames/commands/topics (default)");
                    println!("  detailed  — shows sanitized filenames & commands (respects ignore_paths)");
                    Ok(())
                }
                Some(new_level) => {
                    match send_control(
                        &IpcRequest::SetPrivacy { level: new_level },
                        cfg.behavior.ipc_port,
                    ) {
                        Ok(IpcResponse::Ok { message }) => {
                            println!(
                                "{}",
                                message
                                    .unwrap_or_else(|| format!("Privacy set to '{}'", new_level))
                            );
                            Ok(())
                        }
                        _ => {
                            let mut disk_cfg = Config::load_file_or_default();
                            disk_cfg.privacy.level = new_level;
                            let saved = disk_cfg.save()?;
                            println!(
                                "Privacy set to '{}' in {} (daemon not running; takes effect on next start).",
                                new_level,
                                saved.display()
                            );
                            Ok(())
                        }
                    }
                }
            }
        }
        Some(Commands::Pause { duration }) => {
            let secs = match duration {
                Some(d) => Some(parse_duration_secs(&d)?),
                None => None,
            };
            let cfg = Config::load();
            match send_control(
                &IpcRequest::Pause {
                    duration_secs: secs,
                },
                cfg.behavior.ipc_port,
            )? {
                IpcResponse::Ok { message } => {
                    println!("{}", message.unwrap_or_else(|| "Paused".to_string()));
                    Ok(())
                }
                IpcResponse::Error { message } => Err(message),
                _ => Ok(()),
            }
        }
        Some(Commands::Resume) => {
            let cfg = Config::load();
            match send_control(&IpcRequest::Resume, cfg.behavior.ipc_port)? {
                IpcResponse::Ok { message } => {
                    println!("{}", message.unwrap_or_else(|| "Resumed".to_string()));
                    Ok(())
                }
                IpcResponse::Error { message } => Err(message),
                _ => Ok(()),
            }
        }
        Some(Commands::Config { action }) => match action {
            ConfigAction::Show => {
                let cfg = Config::load();
                let toml_str = toml::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
                println!("{}", toml_str);
                Ok(())
            }
            ConfigAction::Path => {
                println!("{}", config_path().display());
                Ok(())
            }
            ConfigAction::Init { force } => {
                let p = config_path();
                if p.exists() && !force {
                    return Err(format!(
                        "Config already exists at {} (use --force to overwrite)",
                        p.display()
                    ));
                }
                let cfg = Config::default();
                cfg.save_to_path(&p)?;
                println!("Created default config at {}", p.display());
                Ok(())
            }
            ConfigAction::Set { key, value } => handle_config_set(&key, &value),
            ConfigAction::IgnoreAdd { pattern } => {
                let mut cfg = Config::load_file_or_default();
                if !cfg.privacy.ignore_paths.contains(&pattern) {
                    cfg.privacy.ignore_paths.push(pattern.clone());
                    let saved = cfg.save()?;
                    println!("Added '{}' to ignore_paths in {}", pattern, saved.display());
                    notify_daemon_reload(cfg.behavior.ipc_port);
                } else {
                    println!("Pattern '{}' is already in ignore_paths.", pattern);
                }
                Ok(())
            }
            ConfigAction::IgnoreRm { pattern } => {
                let mut cfg = Config::load_file_or_default();
                let before = cfg.privacy.ignore_paths.len();
                cfg.privacy.ignore_paths.retain(|p| p != &pattern);
                if cfg.privacy.ignore_paths.len() < before {
                    let saved = cfg.save()?;
                    println!(
                        "Removed '{}' from ignore_paths in {}",
                        pattern,
                        saved.display()
                    );
                    notify_daemon_reload(cfg.behavior.ipc_port);
                } else {
                    println!("Pattern '{}' not found in ignore_paths.", pattern);
                }
                Ok(())
            }
            ConfigAction::ButtonAdd { label, url } => {
                let label_trimmed = label.trim();
                let url_trimmed = url.trim();
                if label_trimmed.is_empty() || label_trimmed.chars().count() > 32 {
                    return Err("Button label must be between 1 and 32 characters".to_string());
                }
                if (!url_trimmed.starts_with("http://") && !url_trimmed.starts_with("https://"))
                    || url_trimmed.len() > 512
                {
                    return Err(
                        "Button URL must start with http:// or https:// and be <= 512 bytes"
                            .to_string(),
                    );
                }
                let mut cfg = Config::load_file_or_default();
                if cfg.discord.buttons.len() >= 2 {
                    return Err(
                        "Discord allows at most 2 RPC buttons. Run `antigravity-rpc config button-clear` first."
                            .to_string(),
                    );
                }
                cfg.discord.buttons.push(DiscordButton {
                    label: label_trimmed.to_string(),
                    url: url_trimmed.to_string(),
                });
                let saved = cfg.save()?;
                println!("Added Discord RPC button in {}", saved.display());
                notify_daemon_reload(cfg.behavior.ipc_port);
                Ok(())
            }
            ConfigAction::ButtonClear => {
                let mut cfg = Config::load_file_or_default();
                cfg.discord.buttons.clear();
                let saved = cfg.save()?;
                println!("Cleared Discord RPC buttons in {}", saved.display());
                notify_daemon_reload(cfg.behavior.ipc_port);
                Ok(())
            }
        },
        Some(Commands::AppSetup) => {
            print_app_setup_guide();
            Ok(())
        }
        Some(Commands::Test { client_id }) => {
            let mut cfg = Config::load();
            if let Some(id) = client_id {
                let trimmed = id.trim();
                if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_digit()) {
                    return Err(
                        "client-id must be a numeric Discord Application ID (e.g. 1234567890123456789)"
                            .to_string(),
                    );
                }
                cfg.discord.client_id = trimmed.to_string();
            }
            let mut daemon = RpcDaemon::new(cfg, true);
            daemon.send_test_presence()
        }
        Some(Commands::Reload) => {
            let cfg = Config::load();
            match send_control(&IpcRequest::ReloadConfig, cfg.behavior.ipc_port)? {
                IpcResponse::Ok { message } => {
                    println!("{}", message.unwrap_or_else(|| "Reloaded".to_string()));
                    Ok(())
                }
                IpcResponse::Error { message } => Err(message),
                _ => Ok(()),
            }
        }
        Some(Commands::Restart) => {
            let msg = restart_service()?;
            println!("{}", msg);
            Ok(())
        }
        Some(Commands::Stop) => {
            let cfg = Config::load();
            match send_control(&IpcRequest::Shutdown, cfg.behavior.ipc_port)? {
                IpcResponse::Ok { message } => {
                    println!("{}", message.unwrap_or_else(|| "Stopped".to_string()));
                    Ok(())
                }
                IpcResponse::Error { message } => Err(message),
                _ => Ok(()),
            }
        }
    }
}
