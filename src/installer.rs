use crate::config::{atomic_write, config_path, home_dir, Config};
use crate::discord_ipc::DiscordIpcClient;
use crate::ipc_channel::{send_control, IpcRequest, IpcResponse};
use crate::process_monitor::is_antigravity_running;
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const HOOK_KEY: &str = "antigravity-discord-rpc";

pub fn default_hooks_path(global: bool) -> PathBuf {
    if global {
        home_dir().join(".gemini").join("config").join("hooks.json")
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(".agents")
            .join("hooks.json")
    }
}

pub fn current_exe_str() -> Result<String, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not resolve current executable path: {}", e))?;
    Ok(exe.to_string_lossy().to_string())
}

pub fn build_hook_entry(bin_path: &str) -> Value {
    let make_cmd = |event: &str| format!("\"{}\" hook --event {}", bin_path, event);

    json!({
        "enabled": true,
        "SessionStart": [
            {
                "type": "command",
                "command": make_cmd("SessionStart"),
                "timeout": 5
            }
        ],
        "PreInvocation": [
            {
                "type": "command",
                "command": make_cmd("PreInvocation"),
                "timeout": 5
            }
        ],
        "PreToolUse": [
            {
                "matcher": "*",
                "hooks": [
                    {
                        "type": "command",
                        "command": make_cmd("PreToolUse"),
                        "timeout": 5
                    }
                ]
            }
        ],
        "Stop": [
            {
                "type": "command",
                "command": make_cmd("Stop"),
                "timeout": 5
            }
        ]
    })
}

pub fn install_hooks(target: &Path, bin_path: &str) -> Result<(), String> {
    let mut root: Map<String, Value> = if target.exists() {
        let raw = fs::read_to_string(target)
            .map_err(|e| format!("Failed to read existing {:?}: {}", target, e))?;
        if raw.trim().is_empty() {
            Map::new()
        } else {
            let parsed: Value = serde_json::from_str(&raw).map_err(|e| {
                format!(
                    "Existing hooks file {:?} contains invalid JSON ({}). Fix it first so other hooks are not lost.",
                    target, e
                )
            })?;
            parsed.as_object().cloned().ok_or_else(|| {
                format!(
                    "Existing hooks file {:?} must be a JSON object at top level.",
                    target
                )
            })?
        }
    } else {
        Map::new()
    };

    root.insert(HOOK_KEY.to_string(), build_hook_entry(bin_path));
    let pretty = serde_json::to_string_pretty(&Value::Object(root))
        .map_err(|e| format!("Failed to serialize hooks.json: {}", e))?;
    atomic_write(target, &format!("{}\n", pretty))
}

pub fn uninstall_hooks(target: &Path) -> Result<bool, String> {
    if !target.exists() {
        return Ok(false);
    }
    let content =
        fs::read_to_string(target).map_err(|e| format!("Failed to read {:?}: {}", target, e))?;
    let Ok(mut root) = serde_json::from_str::<Map<String, Value>>(&content) else {
        return Ok(false);
    };
    let removed = root.remove(HOOK_KEY).is_some();
    if removed {
        let pretty = serde_json::to_string_pretty(&Value::Object(root))
            .map_err(|e| format!("Failed to serialize hooks.json: {}", e))?;
        atomic_write(target, &format!("{}\n", pretty))?;
    }
    Ok(removed)
}

pub fn is_hooks_installed(target: &Path) -> bool {
    let Ok(content) = fs::read_to_string(target) else {
        return false;
    };
    serde_json::from_str::<Value>(&content)
        .ok()
        .and_then(|v| v.get(HOOK_KEY).cloned())
        .is_some()
}

pub fn install_service(bin_path: &str) -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        install_systemd_service(bin_path)
    }
    #[cfg(target_os = "macos")]
    {
        install_launchd_service(bin_path)
    }
    #[cfg(target_os = "windows")]
    {
        install_windows_autostart(bin_path)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = bin_path;
        Ok("Service auto-install is not supported on this OS; run `antigravity-rpc daemon` manually.".to_string())
    }
}

pub fn uninstall_service() -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        uninstall_systemd_service()
    }
    #[cfg(target_os = "macos")]
    {
        uninstall_launchd_service()
    }
    #[cfg(target_os = "windows")]
    {
        uninstall_windows_autostart()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Ok("No OS service to uninstall on this platform.".to_string())
    }
}

pub fn restart_service() -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        let status = Command::new("systemctl")
            .args(["--user", "restart", "antigravity-rpc.service"])
            .status()
            .map_err(|e| format!("Failed to run systemctl: {}", e))?;
        if status.success() {
            Ok("Restarted systemd user service (antigravity-rpc.service)".to_string())
        } else {
            Err("systemctl --user restart antigravity-rpc.service failed".to_string())
        }
    }
    #[cfg(target_os = "macos")]
    {
        let plist = launchd_plist_path();
        if let Some(uid) = crate::config::current_uid() {
            let service_target = format!("gui/{}/com.zeroo011.antigravity-rpc", uid);
            let status = Command::new("launchctl")
                .args(["kickstart", "-k", &service_target])
                .status();
            if status.map(|s| s.success()).unwrap_or(false) {
                return Ok("Restarted macOS LaunchAgent via launchctl kickstart".to_string());
            }
            let domain = format!("gui/{}", uid);
            let _ = Command::new("launchctl")
                .args(["bootout", &domain, &plist.to_string_lossy()])
                .status();
            let boot = Command::new("launchctl")
                .args(["bootstrap", &domain, &plist.to_string_lossy()])
                .status();
            if boot.map(|s| s.success()).unwrap_or(false) {
                return Ok("Reloaded macOS LaunchAgent".to_string());
            }
        }
        let _ = Command::new("launchctl")
            .args(["unload", &plist.to_string_lossy()])
            .status();
        let status = Command::new("launchctl")
            .args(["load", "-w", &plist.to_string_lossy()])
            .status()
            .map_err(|e| format!("Failed to run launchctl: {}", e))?;
        if status.success() {
            Ok("Reloaded macOS LaunchAgent".to_string())
        } else {
            Err("launchctl load failed".to_string())
        }
    }
    #[cfg(target_os = "windows")]
    {
        let cfg = Config::load();
        let _ = send_control(&IpcRequest::Shutdown, cfg.behavior.ipc_port);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let bin = current_exe_str()?;
        spawn_windows_detached(&bin)?;
        Ok("Restarted background Windows daemon".to_string())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Err("Service restart not supported on this OS".to_string())
    }
}

#[cfg(target_os = "linux")]
fn systemd_service_path() -> PathBuf {
    home_dir()
        .join(".config")
        .join("systemd")
        .join("user")
        .join("antigravity-rpc.service")
}

#[cfg(target_os = "linux")]
fn install_systemd_service(bin_path: &str) -> Result<String, String> {
    if !Path::new("/run/systemd/system").exists() {
        return Ok(
            "systemd is not active on this Linux system; start manually with `antigravity-rpc daemon &`."
                .to_string(),
        );
    }

    let service_path = systemd_service_path();
    if let Some(parent) = service_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create systemd user dir: {}", e))?;
    }

    // Escape `%` specifiers for systemd unit files
    let escaped_bin = bin_path.replace('%', "%%");
    let unit = format!(
        "[Unit]\n\
         Description=Antigravity Discord Rich Presence Daemon\n\
         After=graphical-session.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart=\"{}\" daemon --replace\n\
         Restart=always\n\
         RestartSec=5\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        escaped_bin
    );

    fs::write(&service_path, unit)
        .map_err(|e| format!("Failed to write {:?}: {}", service_path, e))?;

    let reload = Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status();

    match reload {
        Ok(s) if s.success() => {
            let enable = Command::new("systemctl")
                .args(["--user", "enable", "antigravity-rpc.service"])
                .status();
            let restart = Command::new("systemctl")
                .args(["--user", "restart", "antigravity-rpc.service"])
                .status();
            if enable.map(|s| s.success()).unwrap_or(false)
                && restart.map(|s| s.success()).unwrap_or(false)
            {
                Ok(format!(
                    "Installed and started systemd user service: {}",
                    service_path.display()
                ))
            } else {
                Ok(format!(
                    "Wrote unit file {}, but systemctl could not start it automatically (run `systemctl --user enable --now antigravity-rpc.service`).",
                    service_path.display()
                ))
            }
        }
        _ => Ok(format!(
            "Wrote unit file {} (systemctl not available in this environment).",
            service_path.display()
        )),
    }
}

#[cfg(target_os = "linux")]
fn uninstall_systemd_service() -> Result<String, String> {
    let _ = Command::new("systemctl")
        .args(["--user", "disable", "--now", "antigravity-rpc.service"])
        .status();
    let path = systemd_service_path();
    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("Failed to remove {:?}: {}", path, e))?;
    }
    let _ = Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status();
    Ok("Removed systemd user service (antigravity-rpc.service)".to_string())
}

#[cfg(target_os = "macos")]
fn launchd_plist_path() -> PathBuf {
    home_dir()
        .join("Library")
        .join("LaunchAgents")
        .join("com.zeroo011.antigravity-rpc.plist")
}

#[cfg(target_os = "macos")]
fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(target_os = "macos")]
fn install_launchd_service(bin_path: &str) -> Result<String, String> {
    let plist_path = launchd_plist_path();
    if let Some(parent) = plist_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create LaunchAgents dir: {}", e))?;
    }

    let log_dir = home_dir().join("Library").join("Logs");
    let _ = fs::create_dir_all(&log_dir);
    let log_file = xml_escape(&log_dir.join("antigravity-rpc.log").to_string_lossy());
    let escaped_bin = xml_escape(bin_path);

    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.zeroo011.antigravity-rpc</string>
    <key>ProgramArguments</key>
    <array>
        <string>{bin}</string>
        <string>daemon</string>
        <string>--replace</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>StandardOutPath</key>
    <string>{log}</string>
    <key>StandardErrorPath</key>
    <string>{log}</string>
</dict>
</plist>
"#,
        bin = escaped_bin,
        log = log_file
    );

    fs::write(&plist_path, plist)
        .map_err(|e| format!("Failed to write LaunchAgent plist: {}", e))?;

    let plist_str = plist_path.to_string_lossy().to_string();
    let mut loaded = false;
    if let Some(uid) = crate::config::current_uid() {
        let domain = format!("gui/{}", uid);
        let _ = Command::new("launchctl")
            .args(["bootout", &domain, &plist_str])
            .status();
        let boot = Command::new("launchctl")
            .args(["bootstrap", &domain, &plist_str])
            .status();
        loaded = boot.map(|s| s.success()).unwrap_or(false);
    }

    if !loaded {
        let _ = Command::new("launchctl")
            .args(["unload", &plist_str])
            .status();
        let _ = Command::new("launchctl")
            .args(["load", "-w", &plist_str])
            .status();
    }

    Ok(format!(
        "Installed and loaded macOS LaunchAgent: {}",
        plist_path.display()
    ))
}

#[cfg(target_os = "macos")]
fn uninstall_launchd_service() -> Result<String, String> {
    let plist_path = launchd_plist_path();
    let plist_str = plist_path.to_string_lossy().to_string();
    if let Some(uid) = crate::config::current_uid() {
        let domain = format!("gui/{}", uid);
        let _ = Command::new("launchctl")
            .args(["bootout", &domain, &plist_str])
            .status();
    }
    let _ = Command::new("launchctl")
        .args(["unload", "-w", &plist_str])
        .status();
    if plist_path.exists() {
        let _ = fs::remove_file(&plist_path);
    }
    Ok("Removed macOS LaunchAgent".to_string())
}

#[cfg(target_os = "windows")]
fn windows_vbs_launcher_path() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return PathBuf::from(local)
                .join("antigravity-rpc")
                .join("launch-daemon.vbs");
        }
    }
    home_dir().join(".antigravity-rpc-launch.vbs")
}

#[cfg(target_os = "windows")]
fn spawn_windows_detached(bin_path: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    Command::new(bin_path)
        .args(["daemon", "--replace"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn()
        .map_err(|e| format!("Failed to start daemon in background: {}", e))?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn install_windows_autostart(bin_path: &str) -> Result<String, String> {
    // Gracefully stop any already-running instance before launching the updated daemon
    let cfg = Config::load();
    if send_control(&IpcRequest::Shutdown, cfg.behavior.ipc_port).is_ok() {
        std::thread::sleep(std::time::Duration::from_millis(300));
    }

    // Use a silent VBScript launcher with wscript.exe so Windows login never flashes a console window.
    let vbs_path = windows_vbs_launcher_path();
    if let Some(parent) = vbs_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let escaped_vbs_bin = bin_path.replace('"', "\"\"");
    let vbs_content = format!(
        "CreateObject(\"WScript.Shell\").Run \"\"\"{}\"\" daemon --replace\", 0, False\r\n",
        escaped_vbs_bin
    );
    fs::write(&vbs_path, vbs_content).map_err(|e| {
        format!(
            "Failed to write Windows silent launcher {:?}: {}",
            vbs_path, e
        )
    })?;

    let cmd_value = format!("wscript.exe \"{}\"", vbs_path.display());
    let status = Command::new("reg")
        .args([
            "add",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            "/v",
            "AntigravityDiscordRPC",
            "/t",
            "REG_SZ",
            "/d",
            &cmd_value,
            "/f",
        ])
        .status()
        .map_err(|e| format!("Failed to register Windows autostart: {}", e))?;

    spawn_windows_detached(bin_path)?;
    if status.success() {
        Ok(format!(
            "Registered silent Windows autostart ({}) and started daemon",
            vbs_path.display()
        ))
    } else {
        Ok("Started daemon (registry autostart registration returned non-zero)".to_string())
    }
}

#[cfg(target_os = "windows")]
fn uninstall_windows_autostart() -> Result<String, String> {
    let cfg = Config::load();
    let _ = send_control(&IpcRequest::Shutdown, cfg.behavior.ipc_port);
    let _ = Command::new("reg")
        .args([
            "delete",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            "/v",
            "AntigravityDiscordRPC",
            "/f",
        ])
        .status();
    let vbs_path = windows_vbs_launcher_path();
    if vbs_path.exists() {
        let _ = fs::remove_file(&vbs_path);
    }
    Ok("Stopped daemon and removed Windows autostart entry".to_string())
}

pub fn print_doctor() {
    let cfg = Config::load();
    let cfg_path = config_path();
    let hooks_path = default_hooks_path(true);
    let exe = current_exe_str().unwrap_or_else(|_| "<unknown>".to_string());

    println!("=== Antigravity Discord RPC Doctor ===");
    println!("Version:      {}", env!("CARGO_PKG_VERSION"));
    println!("Binary:       {}", exe);
    println!(
        "Config file:  {} ({})",
        cfg_path.display(),
        if cfg_path.exists() {
            "exists"
        } else {
            "using defaults — run `antigravity-rpc config init` to create"
        }
    );
    println!(
        "Hooks file:   {} ({})",
        hooks_path.display(),
        if is_hooks_installed(&hooks_path) {
            "installed"
        } else {
            "NOT installed — run `antigravity-rpc install`"
        }
    );
    println!("Privacy mode: {}", cfg.privacy.level);
    println!("Language:     {}", cfg.behavior.language);
    println!("Timer mode:   {}", cfg.behavior.timer_mode);
    println!(
        "Client ID:    {}{}",
        cfg.discord.client_id,
        if cfg.discord.is_default_client_id() {
            " (default fallback — run `antigravity-rpc app-setup` to use custom Antigravity branding)"
        } else {
            " (custom)"
        }
    );

    let endpoints = DiscordIpcClient::detected_endpoints();
    if endpoints.is_empty() {
        println!("Discord IPC:  not found (is Discord Desktop running?)");
    } else {
        println!("Discord IPC:  found ({})", endpoints.join(", "));
    }

    println!(
        "Antigravity:  {}",
        if is_antigravity_running() {
            "running"
        } else {
            "not detected"
        }
    );

    match send_control(&IpcRequest::GetStatus, cfg.behavior.ipc_port) {
        Ok(IpcResponse::Status { data }) => {
            println!(
                "Daemon:       running (PID {}, uptime {}s, discord_connected={}, state=\"{}\")",
                data.pid, data.uptime_secs, data.discord_connected, data.current_state
            );
        }
        Ok(_) => println!("Daemon:       reachable"),
        Err(_) => println!(
            "Daemon:       NOT running (run `antigravity-rpc install` or `antigravity-rpc daemon`)"
        ),
    }
}

pub fn print_app_setup_guide() {
    let cfg = Config::load();
    println!(
        r#"=== Custom Discord Application Setup ===

By default, Antigravity Discord RPC uses a public fallback Client ID, so Discord
may show "Visual Studio Code" and a default icon until you link your own app.

To display "Antigravity" with your own logo & status icons:

1. Open Discord Developer Portal:
   https://discord.com/developers/applications

2. Click "New Application" and name it:
   Antigravity   (or "Google Antigravity")

3. Copy the "Application ID" (Client ID) from General Information.

4. (Optional) Go to "Rich Presence" -> "Art Assets" and upload icons with keys:
   - {large_image}   (main logo, e.g. 512x512 PNG)
   - {thinking}       (small icon for vibecoding/thinking)
   - {coding}         (small icon for editing/reading)
   - {terminal}       (small icon for terminal commands)
   - {idle}           (small icon for idle)

   Tip: Discord RPC also supports direct HTTPS image URLs for `large_image`
   and small icons in config.toml if you don't want to upload Art Assets!

5. Apply your Client ID with one command (daemon reloads automatically):
   antigravity-rpc config set client-id YOUR_APPLICATION_ID

   Optional extras:
   antigravity-rpc config set large-image antigravity_logo
   antigravity-rpc config set large-text "Google Antigravity"
"#,
        large_image = cfg.discord.large_image,
        thinking = cfg.discord.small_icons.thinking,
        coding = cfg.discord.small_icons.coding,
        terminal = cfg.discord.small_icons.terminal,
        idle = cfg.discord.small_icons.idle,
    );
}
