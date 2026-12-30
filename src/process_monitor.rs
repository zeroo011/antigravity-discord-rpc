use std::path::Path;

/// Detects whether Google Antigravity (Desktop, IDE, CLI, or its language server) is currently running.
pub fn is_antigravity_running() -> bool {
    #[cfg(target_os = "linux")]
    {
        is_antigravity_running_linux()
    }

    #[cfg(target_os = "macos")]
    {
        is_antigravity_running_macos()
    }

    #[cfg(target_os = "windows")]
    {
        is_antigravity_running_windows()
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        true
    }
}

fn is_self_process_name(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("antigravity-rpc")
        || lower.contains("antigravity_rpc")
        || lower.contains("antigravity-discord-rpc")
}

/// Pure predicate so process matching rules can be unit-tested across all platforms.
pub fn matches_antigravity_process(comm: &str, exe_path: &str, cmdline: &str) -> bool {
    if is_self_process_name(comm) || is_self_process_name(exe_path) || is_self_process_name(cmdline)
    {
        return false;
    }

    let comm_l = comm.trim().to_lowercase();
    let exe_l = exe_path.trim().replace('\\', "/").to_lowercase();
    let cmd_l = cmdline.trim().replace('\\', "/").to_lowercase();

    // Direct Antigravity app / IDE / CLI executable names
    if comm_l == "antigravity"
        || comm_l == "antigravity-app"
        || comm_l == "antigravity-ide"
        || comm_l == "antigravity.exe"
        || comm_l == "antigravity-app.exe"
        || comm_l.starts_with("antigravity-")
    {
        return true;
    }

    let exe_name = Path::new(&exe_l)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if exe_name == "antigravity"
        || exe_name == "antigravity-app"
        || exe_name == "antigravity-ide"
        || exe_name == "antigravity.exe"
        || exe_name == "antigravity-app.exe"
    {
        return true;
    }

    // Known installation paths (Linux /opt/Antigravity, macOS Antigravity.app, etc.)
    if exe_l.contains("/antigravity/")
        || exe_l.contains("/antigravity.app/")
        || cmd_l.contains("/opt/antigravity/")
        || cmd_l.contains("antigravity.app/contents/")
    {
        return true;
    }

    // Antigravity language server specifically (avoid matching rust-analyzer, gopls, etc.)
    if (comm_l.contains("language_server") || exe_name.contains("language_server"))
        && (exe_l.contains("antigravity")
            || exe_l.contains(".gemini")
            || cmd_l.contains("antigravity"))
    {
        return true;
    }

    false
}

#[cfg(target_os = "linux")]
fn is_antigravity_running_linux() -> bool {
    let my_pid = std::process::id().to_string();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return true;
    };

    for entry in entries.flatten() {
        let name = entry.file_name();
        let pid_str = name.to_string_lossy();
        if pid_str == my_pid || !pid_str.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }

        let proc_dir = entry.path();
        let comm = std::fs::read_to_string(proc_dir.join("comm")).unwrap_or_default();
        let exe = std::fs::read_link(proc_dir.join("exe"))
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        // Fast-path check on comm & exe before reading potentially huge cmdline
        if matches_antigravity_process(&comm, &exe, "") {
            return true;
        }

        // Only inspect cmdline if comm looks potentially relevant (electron/node/language_server/agy)
        let comm_l = comm.trim().to_lowercase();
        if comm_l.contains("antigrav")
            || comm_l.contains("language_server")
            || comm_l == "electron"
            || comm_l == "agy"
        {
            let cmdline_raw = std::fs::read(proc_dir.join("cmdline")).unwrap_or_default();
            let cmdline = String::from_utf8_lossy(&cmdline_raw).replace('\0', " ");
            if matches_antigravity_process(&comm, &exe, &cmdline) {
                return true;
            }
        }
    }

    false
}

#[cfg(target_os = "macos")]
fn is_antigravity_running_macos() -> bool {
    let my_pid = std::process::id().to_string();
    let output = std::process::Command::new("ps")
        .args(["-Ao", "pid=,comm=,args="])
        .output();

    let Ok(out) = output else {
        return true;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let pid = parts.next().unwrap_or("");
        if pid == my_pid {
            continue;
        }
        let comm = parts.next().unwrap_or("");
        let args = trimmed;
        if matches_antigravity_process(comm, comm, args) {
            return true;
        }
    }
    false
}

#[cfg(target_os = "windows")]
fn is_antigravity_running_windows() -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let output = std::process::Command::new("tasklist")
        .args(["/FO", "CSV", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    let Ok(out) = output else {
        return true;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let exe = line
            .split(',')
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches('"');
        if matches_antigravity_process(exe, exe, "") {
            return true;
        }
    }
    false
}
