use antigravity_rpc::config::{parse_duration_secs, Config, Language, PrivacyLevel};
use antigravity_rpc::hook::{is_ignored_tool, parse_hook_payload};
use antigravity_rpc::installer::{install_hooks, is_hooks_installed, uninstall_hooks};
use antigravity_rpc::ipc_channel::{
    send_control_tcp, send_hook_event_tcp, IpcRequest, IpcResponse, LocalIpcServer,
};
use antigravity_rpc::privacy::{
    is_ignored_path, render_status, sanitize_command, sanitize_filename, truncate_chars,
    ActivityKind, HookEvent,
};
use antigravity_rpc::process_monitor::{matches_antigravity_process, parse_macos_ps_line};
use serde_json::json;
use std::time::Duration;

#[test]
fn test_utf8_safe_truncation() {
    let ru = "Запускает длинную команду на русском языке для проверки";
    let t = truncate_chars(ru, 20);
    assert!(t.chars().count() <= 20);
    assert!(t.ends_with("..."));
    assert_eq!(truncate_chars("коротко", 20), "коротко");
}

#[test]
fn test_sanitize_filename() {
    assert_eq!(
        sanitize_filename("/home/vlad/secret_project/src/app.rs").as_deref(),
        Some("app.rs")
    );
    assert_eq!(
        sanitize_filename(r"C:\Users\Admin\Project\index.ts").as_deref(),
        Some("index.ts")
    );
    assert_eq!(sanitize_filename(""), None);
}

#[test]
fn test_sanitize_command_redacts_secrets() {
    // Normal command
    assert_eq!(
        sanitize_command("cargo test", "").as_deref(),
        Some("cargo test")
    );

    // Key=Value token
    let cmd1 = "curl -H 'Authorization: token=ghp_secret12345' https://api.github.com";
    let out1 = sanitize_command(cmd1, "").unwrap();
    assert!(!out1.contains("ghp_secret12345"));
    assert!(out1.contains("[redacted]"));

    // Space-separated Bearer & --password
    let cmd2 = "curl -H Bearer supersecret123 --password mypass https://example.com";
    let out2 = sanitize_command(cmd2, "").unwrap();
    assert!(!out2.contains("supersecret123"));
    assert!(!out2.contains("mypass"));

    // URL with embedded credentials
    let cmd3 = "psql postgres://admin:topsecret@db.internal:5432/prod";
    let out3 = sanitize_command(cmd3, "").unwrap();
    assert!(!out3.contains("topsecret"));
    assert!(out3.contains("[redacted-url]"));

    // SSH user@host
    let cmd4 = "ssh root@192.168.1.50 uptime";
    let out4 = sanitize_command(cmd4, "").unwrap();
    assert!(!out4.contains("192.168.1.50"));
    assert!(out4.contains("[host]"));
}

#[test]
fn test_ignore_paths_matching() {
    let patterns = vec![
        ".env".to_string(),
        ".env.*".to_string(),
        "*secret*".to_string(),
        "/home/vlad/private/*".to_string(),
    ];
    assert!(is_ignored_path("/app/.env", &patterns));
    assert!(is_ignored_path("/app/.env.production", &patterns));
    assert!(is_ignored_path("/app/my_SECRET_keys.json", &patterns));
    assert!(is_ignored_path("/home/vlad/private/notes.md", &patterns));
    assert!(!is_ignored_path("/home/vlad/public/main.rs", &patterns));
}

#[test]
fn test_privacy_balanced_hides_filenames_and_topics() {
    let mut cfg = Config::default();
    cfg.privacy.level = PrivacyLevel::Balanced;
    cfg.behavior.language = Language::Ru;

    let edit_raw = json!({
        "modelName": "Gemini Pro",
        "toolCall": {
            "name": "edit_file",
            "args": { "Path": "/home/vlad/secret-repo/tg-bot.sh" }
        }
    });
    let ev = parse_hook_payload("PreToolUse", &edit_raw, &cfg).unwrap();
    assert_eq!(ev.kind, ActivityKind::Editing);
    assert!(ev.filename.is_none(), "Balanced mode must strip filename");

    let rendered = render_status(&ev, &cfg);
    assert_eq!(rendered.state, "Редактирует код");
    assert!(!rendered
        .details
        .as_deref()
        .unwrap_or("")
        .contains("tg-bot.sh"));

    let cmd_raw = json!({
        "toolCall": {
            "name": "run_command",
            "args": {
                "CommandLine": "deploy.sh --prod",
                "toolSummary": "Deploy secret production database"
            }
        }
    });
    let ev_cmd = parse_hook_payload("PreToolUse", &cmd_raw, &cfg).unwrap();
    assert_eq!(ev_cmd.kind, ActivityKind::Terminal);
    assert!(
        ev_cmd.command_summary.is_none(),
        "Balanced mode must hide command summary/topic"
    );
    let rendered_cmd = render_status(&ev_cmd, &cfg);
    assert_eq!(rendered_cmd.state, "Запускает команду");
    assert!(!rendered_cmd
        .details
        .as_deref()
        .unwrap_or("")
        .contains("Deploy secret"));
}

#[test]
fn test_privacy_strict_collapses_all_activity_to_stealth() {
    let mut cfg = Config::default();
    cfg.privacy.level = PrivacyLevel::Strict;
    cfg.behavior.language = Language::Ru;

    let edit_raw = json!({
        "toolCall": {
            "name": "edit_file",
            "args": { "Path": "/home/vlad/project/main.rs" }
        }
    });
    let ev = parse_hook_payload("PreToolUse", &edit_raw, &cfg).unwrap();
    assert_eq!(ev.kind, ActivityKind::Stealth);
    let rendered = render_status(&ev, &cfg);
    assert_eq!(rendered.state, "Работает в Antigravity");
    assert_eq!(rendered.details.as_deref(), Some("Приватная сессия"));

    // Stop should still produce Idle
    let stop_ev = parse_hook_payload("Stop", &json!({}), &cfg).unwrap();
    assert_eq!(stop_ev.kind, ActivityKind::Idle);
}

#[test]
fn test_privacy_detailed_shows_safe_file_but_redacts_ignored_file() {
    let mut cfg = Config::default();
    cfg.privacy.level = PrivacyLevel::Detailed;
    cfg.behavior.language = Language::En;

    let normal_raw = json!({
        "toolCall": {
            "name": "edit_file",
            "args": { "Path": "/home/vlad/project/src/server.rs" }
        }
    });
    let ev = parse_hook_payload("PreToolUse", &normal_raw, &cfg).unwrap();
    let rendered = render_status(&ev, &cfg);
    assert_eq!(rendered.state, "Editing code");
    assert_eq!(rendered.details.as_deref(), Some("File: server.rs"));

    // Sensitive file (.env) must still be redacted even in Detailed mode!
    let secret_raw = json!({
        "toolCall": {
            "name": "edit_file",
            "args": { "Path": "/home/vlad/project/.env.local" }
        }
    });
    let secret_ev = parse_hook_payload("PreToolUse", &secret_raw, &cfg).unwrap();
    assert!(secret_ev.sensitive_context);
    assert!(secret_ev.filename.is_none());
    let rendered_secret = render_status(&secret_ev, &cfg);
    assert!(!rendered_secret
        .details
        .as_deref()
        .unwrap_or("")
        .contains(".env"));
}

#[test]
fn test_ignored_internal_tools() {
    let cfg = Config::default();
    assert!(is_ignored_tool("update_focus"));
    assert!(is_ignored_tool("update_steps"));

    let raw = json!({
        "toolCall": {
            "name": "update_focus",
            "args": { "focus": "Inspecting auth token" }
        }
    });
    assert!(parse_hook_payload("PreToolUse", &raw, &cfg).is_none());
}

#[test]
fn test_process_monitor_matching_precision() {
    // True positives
    assert!(matches_antigravity_process(
        "antigravity-app",
        "/opt/Antigravity/antigravity-app",
        ""
    ));
    assert!(matches_antigravity_process(
        "Antigravity.exe",
        "Antigravity.exe",
        ""
    ));
    assert!(matches_antigravity_process(
        "language_server",
        "/home/vlad/.gemini/antigravity/bin/language_server_linux_x64",
        ""
    ));

    // True negatives (must NOT false-trigger)
    assert!(!matches_antigravity_process(
        "antigravity-rpc",
        "/home/vlad/.local/bin/antigravity-rpc",
        "antigravity-rpc daemon"
    ));
    assert!(!matches_antigravity_process(
        "rust-analyzer",
        "/usr/bin/rust-analyzer",
        "rust-analyzer language_server"
    ));
    assert!(!matches_antigravity_process(
        "firefox",
        "/usr/lib/firefox/firefox",
        "firefox https://github.com/zeroo011/antigravity-discord-rpc"
    ));
}

#[test]
fn test_config_roundtrip_and_hooks_install_preserves_existing() {
    let tmp = std::env::temp_dir().join(format!("ag_rpc_test_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp);

    // Config save/load
    let cfg_file = tmp.join("config.toml");
    let mut cfg = Config::default();
    cfg.privacy.level = PrivacyLevel::Strict;
    cfg.discord.client_id = "123456789012345678".to_string();
    cfg.behavior.language = Language::En;
    cfg.save_to_path(&cfg_file).unwrap();

    let loaded = Config::load_from_path(&cfg_file).unwrap();
    assert_eq!(loaded, cfg);

    // Hooks install/uninstall preserves other user hooks
    let hooks_file = tmp.join("hooks.json");
    std::fs::write(&hooks_file, r#"{"other-plugin": {"enabled": true}}"#).unwrap();

    install_hooks(&hooks_file, "/usr/local/bin/antigravity-rpc").unwrap();
    assert!(is_hooks_installed(&hooks_file));

    let content: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&hooks_file).unwrap()).unwrap();
    assert!(content.get("other-plugin").is_some());
    assert!(content.get("antigravity-discord-rpc").is_some());

    assert!(uninstall_hooks(&hooks_file).unwrap());
    assert!(!is_hooks_installed(&hooks_file));

    let after: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&hooks_file).unwrap()).unwrap();
    assert!(after.get("other-plugin").is_some());

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn test_local_ipc_tcp_roundtrip() {
    // Use an ephemeral high port and TCP-only so tests never touch a live daemon's Unix socket
    let port: u16 = 49184;
    let (_server, rx) = LocalIpcServer::start_tcp_only(port).unwrap();

    let ev = HookEvent {
        kind: ActivityKind::Thinking,
        filename: None,
        command_summary: None,
        tool_name: None,
        subagent_role: None,
        model: None,
        sensitive_context: false,
    };

    assert!(send_hook_event_tcp(ev.clone(), port));
    let incoming = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    match incoming.request {
        IpcRequest::HookEvent { event } => assert_eq!(event, ev),
        other => panic!("Expected HookEvent, got {:?}", other),
    }

    // Test request-response control call
    let handle = std::thread::spawn(move || send_control_tcp(&IpcRequest::ReloadConfig, port));
    let ctrl_in = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(matches!(ctrl_in.request, IpcRequest::ReloadConfig));
    ctrl_in
        .reply_tx
        .unwrap()
        .send(IpcResponse::Ok {
            message: Some("reloaded".to_string()),
        })
        .unwrap();

    let resp = handle.join().unwrap().unwrap();
    assert!(matches!(resp, IpcResponse::Ok { .. }));
}

#[test]
fn test_tool_summary_secret_redaction_and_token_flag() {
    // Regression: toolSummary previously bypassed secret redaction in detailed mode
    let summary_with_secret = "SSH to root@10.0.0.5 with token ghp_secret123456";
    let sanitized = sanitize_command("echo hi", summary_with_secret).unwrap();
    assert!(!sanitized.contains("10.0.0.5"));
    assert!(!sanitized.contains("ghp_secret123456"));
    assert!(sanitized.contains("[host]"));
    assert!(sanitized.contains("[redacted]"));

    // Regression: space-separated `Authorization: token <opaque>`
    let cmd = "curl -H 'Authorization: token my_opaque_secret_value' https://api.example.com";
    let out = sanitize_command(cmd, "").unwrap();
    assert!(!out.contains("my_opaque_secret_value"));
}

#[test]
fn test_ignore_paths_directory_prefix_precision() {
    let patterns = vec!["/home/vlad/work".to_string()];
    assert!(is_ignored_path("/home/vlad/work/app.rs", &patterns));
    assert!(is_ignored_path("/home/vlad/work/sub/file.ts", &patterns));
    // Must NOT falsely match a sibling directory with a shared prefix
    assert!(!is_ignored_path("/home/vlad/workshop/app.rs", &patterns));
}

#[test]
fn test_detailed_mode_fallback_when_filename_missing() {
    let mut cfg = Config::default();
    cfg.privacy.level = PrivacyLevel::Detailed;
    cfg.behavior.language = Language::En;

    let ev = HookEvent {
        kind: ActivityKind::Editing,
        filename: None,
        command_summary: None,
        tool_name: Some("edit_file".to_string()),
        subagent_role: None,
        model: None,
        sensitive_context: false,
    };
    let rendered = render_status(&ev, &cfg);
    assert_eq!(rendered.state, "Editing code");
    assert_eq!(rendered.details.as_deref(), Some("Writing code"));
}

#[test]
fn test_stalled_ipc_client_does_not_block_server() {
    let port: u16 = 49185;
    let (_server, rx) = LocalIpcServer::start_tcp_only(port).unwrap();

    // Connect a stalled client that sends nothing and stays open
    let _stalled = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();

    // Wait slightly longer than CLIENT_IO_TIMEOUT (500ms) and ensure next request still succeeds
    std::thread::sleep(Duration::from_millis(650));

    let ev = HookEvent {
        kind: ActivityKind::Research,
        filename: None,
        command_summary: None,
        tool_name: None,
        subagent_role: None,
        model: None,
        sensitive_context: false,
    };
    assert!(send_hook_event_tcp(ev.clone(), port));
    let incoming = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    match incoming.request {
        IpcRequest::HookEvent { event } => assert_eq!(event, ev),
        other => panic!("Expected HookEvent, got {:?}", other),
    }
}

#[test]
fn test_macos_ps_line_with_spaces_in_app_bundle() {
    let line = "  4821 /Applications/Google Antigravity.app/Contents/MacOS/Antigravity --ozone-platform=auto";
    let (pid, args) = parse_macos_ps_line(line).unwrap();
    assert_eq!(pid, "4821");
    let exe_candidate = args.split(" --").next().unwrap_or(args).trim();
    assert!(matches_antigravity_process(
        "Antigravity",
        exe_candidate,
        args
    ));

    // macOS Electron helper process
    let helper = "  4900 /Applications/Antigravity.app/Contents/Frameworks/Antigravity Helper (Renderer).app/Contents/MacOS/Antigravity Helper (Renderer) --type=renderer";
    let (_, h_args) = parse_macos_ps_line(helper).unwrap();
    assert!(matches_antigravity_process("", "", h_args));

    // Must still ignore antigravity-rpc itself on macOS
    let self_line = "  5100 /Users/vlad/.local/bin/antigravity-rpc daemon --replace";
    let (_, s_args) = parse_macos_ps_line(self_line).unwrap();
    assert!(!matches_antigravity_process("antigravity-rpc", "", s_args));
}

#[test]
fn test_linux_appimage_and_windows_exe_matching() {
    // Linux AppImage mount path
    assert!(matches_antigravity_process(
        "antigravity-x86",
        "/tmp/.mount_AntigrABC123/antigravity-app",
        ""
    ));
    // Windows CLI & Desktop executables
    assert!(matches_antigravity_process("agy.exe", "agy.exe", ""));
    assert!(matches_antigravity_process(
        "Antigravity-App.exe",
        "Antigravity-App.exe",
        ""
    ));
    // Never match our own binary on Windows
    assert!(!matches_antigravity_process(
        "antigravity-rpc.exe",
        "antigravity-rpc.exe",
        ""
    ));
}

#[cfg(unix)]
#[test]
fn test_unix_uid_always_available() {
    assert!(antigravity_rpc::config::current_uid().is_some());
}

#[test]
fn test_parse_duration_edge_cases() {
    assert_eq!(parse_duration_secs("45").unwrap(), 45);
    assert_eq!(parse_duration_secs("30m").unwrap(), 1800);
    assert_eq!(parse_duration_secs("1h30m").unwrap(), 5400);
    assert!(parse_duration_secs("0").is_err());
    assert!(parse_duration_secs("0m").is_err());
    assert!(parse_duration_secs("").is_err());
    // Must reject huge durations instead of overflowing/panicking Instant/SystemTime
    assert!(parse_duration_secs("999999999999999s").is_err());
    assert!(parse_duration_secs("9999d").is_err());
}

#[test]
fn test_quoted_and_flag_ignored_paths_in_commands() {
    let mut cfg = Config::default();
    cfg.privacy.level = PrivacyLevel::Detailed;

    // Quoted .env in shell command
    let raw1 = json!({
        "toolCall": {
            "name": "run_command",
            "args": { "CommandLine": "cat \"/app/.env\"; echo ok" }
        }
    });
    let ev1 = parse_hook_payload("PreToolUse", &raw1, &cfg).unwrap();
    assert!(ev1.sensitive_context, "Quoted .env must trigger redaction");
    assert!(ev1.command_summary.is_none());

    // flag=path format (--env-file=.env.prod)
    let raw2 = json!({
        "toolCall": {
            "name": "run_command",
            "args": { "CommandLine": "docker compose --env-file=.env.prod up" }
        }
    });
    let ev2 = parse_hook_payload("PreToolUse", &raw2, &cfg).unwrap();
    assert!(
        ev2.sensitive_context,
        "--env-file=.env.prod must trigger redaction"
    );
    assert!(ev2.command_summary.is_none());

    // Sensitive filename mentioned inside toolSummary sentence
    let raw3 = json!({
        "toolCall": {
            "name": "run_command",
            "args": { "CommandLine": "ls", "toolSummary": "Inspect .env values" }
        }
    });
    let ev3 = parse_hook_payload("PreToolUse", &raw3, &cfg).unwrap();
    assert!(
        ev3.sensitive_context,
        "toolSummary mentioning .env must trigger redaction"
    );
    assert!(ev3.command_summary.is_none());
}

#[test]
fn test_install_hooks_refuses_to_clobber_invalid_json() {
    let tmp = std::env::temp_dir().join(format!("ag_rpc_badjson_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp);
    let hooks_file = tmp.join("hooks.json");
    let broken = "{ \"my-custom-hook\": { broken json }";
    std::fs::write(&hooks_file, broken).unwrap();

    let res = install_hooks(&hooks_file, "/usr/local/bin/antigravity-rpc");
    assert!(res.is_err(), "install_hooks must fail on corrupted JSON");
    // Original file content must remain completely untouched
    assert_eq!(std::fs::read_to_string(&hooks_file).unwrap(), broken);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[cfg(unix)]
#[test]
fn test_unix_socket_drop_preserves_replaced_socket_inode() {
    let tmp = std::env::temp_dir().join(format!("ag_rpc_sock_race_{}.sock", std::process::id()));
    std::env::set_var("ANTIGRAVITY_RPC_SOCKET", &tmp);

    let (server1, _rx1) = LocalIpcServer::start(49186).unwrap();
    assert!(tmp.exists());

    // Simulate a replacement daemon unlinking and binding a new socket at the same path
    let (server2, _rx2) = LocalIpcServer::start(49187).unwrap();
    assert!(tmp.exists());

    // Dropping the old server MUST NOT delete the new server's socket
    drop(server1);
    assert!(
        tmp.exists(),
        "Dropping old LocalIpcServer must not unlink replacement socket"
    );

    drop(server2);
    assert!(
        !tmp.exists(),
        "Dropping active LocalIpcServer should clean up its own socket"
    );
    std::env::remove_var("ANTIGRAVITY_RPC_SOCKET");
}
