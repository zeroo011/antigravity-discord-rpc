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
/// Note: `is_self_process_name` is checked ONLY against executable identity (`comm`, `exe_path`,
/// and `argv[0]`), NOT arbitrary workspace/file arguments in `cmdline`, so opening the
/// `antigravity-discord-rpc` repository inside Antigravity does not hide Antigravity itself!
pub fn matches_antigravity_process(comm: &str, exe_path: &str, cmdline: &str) -> bool {
    let argv0 = cmdline.split_whitespace().next().unwrap_or("");
    if is_self_process_name(comm) || is_self_process_name(exe_path) || is_self_process_name(argv0) {
        return false;
    }

    let comm_l = comm.trim().to_lowercase();
    let exe_l_raw = exe_path.trim().replace('\\', "/").to_lowercase();
    // Linux appends " (deleted)" to /proc/<pid>/exe after in-place package upgrades
    let exe_l = exe_l_raw
        .strip_suffix(" (deleted)")
        .unwrap_or(&exe_l_raw)
        .trim();
    let cmd_l = cmdline.trim().replace('\\', "/").to_lowercase();

    // Direct Antigravity app / IDE / CLI executable names
    if comm_l == "antigravity"
        || comm_l == "antigravity-app"
        || comm_l == "antigravity-ide"
        || comm_l == "antigravity.exe"
        || comm_l == "antigravity-app.exe"
        || comm_l == "google antigravity.exe"
        || comm_l == "agy"
        || comm_l == "agy.exe"
        || comm_l.starts_with("antigravity")
    {
        return true;
    }

    let exe_name = Path::new(exe_l)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if exe_name == "antigravity"
        || exe_name == "antigravity-app"
        || exe_name == "antigravity-ide"
        || exe_name == "antigravity.exe"
        || exe_name == "antigravity-app.exe"
        || exe_name == "google antigravity.exe"
        || exe_name == "agy"
        || exe_name == "agy.exe"
        || exe_name.starts_with("antigravity")
    {
        return true;
    }

    // Known installation paths (Linux /opt, /usr/share, /usr/lib, Flatpak, Snap, AppImage; macOS .app)
    if exe_l.contains("/antigravity/")
        || exe_l.contains("antigravity.app/")
        || exe_l.contains(".mount_antigr")
        || exe_l.contains("antigravity helper")
        || cmd_l.contains("/opt/antigravity/")
        || cmd_l.contains("/usr/share/antigravity/")
        || cmd_l.contains("/usr/lib/antigravity/")
        || cmd_l.contains("/app/extra/antigravity/")
        || cmd_l.contains("/snap/antigravity/")
        || cmd_l.contains("antigravity.app/contents/")
        || cmd_l.contains("antigravity helper")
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

        // Only inspect cmdline if comm looks potentially relevant (electron*, node, language_server, agy)
        let comm_l = comm.trim().to_lowercase();
        if comm_l.contains("antigrav")
            || comm_l.contains("language_server")
            || comm_l.starts_with("electron")
            || comm_l == "node"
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

/// Parses a single line from `ps -Ao pid=,comm=` on macOS.
/// On macOS BSD `ps`, `comm` prints ONLY the executable path (preserving spaces like
/// `/Applications/Google Antigravity.app/Contents/MacOS/Antigravity`) with NO arguments,
/// preventing false positives from editors opening files under an `antigravity` directory.
pub fn parse_macos_ps_comm_line(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (pid, rest) = trimmed.split_once(char::is_whitespace)?;
    let exe_path = rest.trim();
    if pid.is_empty() || exe_path.is_empty() {
        return None;
    }
    Some((pid, exe_path))
}

#[cfg(target_os = "macos")]
fn is_antigravity_running_macos() -> bool {
    let my_pid = std::process::id().to_string();
    let output = std::process::Command::new("ps")
        .args(["-Ao", "pid=,comm="])
        .output();

    let Ok(out) = output else {
        return true;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let Some((pid, exe_path)) = parse_macos_ps_comm_line(line) else {
            continue;
        };
        if pid == my_pid {
            continue;
        }
        let comm = Path::new(exe_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if matches_antigravity_process(comm, exe_path, "") {
            return true;
        }
    }
    false
}

#[cfg(target_os = "windows")]
fn is_antigravity_running_windows() -> bool {
    // Native Win32 Toolhelp32 snapshot: zero subprocesses, <0.2ms, Unicode-safe.
    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const INVALID_HANDLE_VALUE: isize = -1;

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> isize;
        fn Process32FirstW(h_snapshot: isize, lppe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(h_snapshot: isize, lppe: *mut ProcessEntry32W) -> i32;
        fn CloseHandle(h_object: isize) -> i32;
    }

    let my_pid = std::process::id();
    // SAFETY: Standard Win32 Toolhelp32 enumeration with properly sized struct and guaranteed CloseHandle.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE || snapshot == 0 {
            return true;
        }

        let mut entry: ProcessEntry32W = std::mem::zeroed();
        entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;

        let mut found = false;
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                if entry.th32_process_id != my_pid {
                    let nul_pos = entry
                        .sz_exe_file
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.sz_exe_file.len());
                    let exe = String::from_utf16_lossy(&entry.sz_exe_file[..nul_pos]);
                    if matches_antigravity_process(&exe, &exe, "") {
                        found = true;
                        break;
                    }
                }
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }

        CloseHandle(snapshot);
        found
    }
}
