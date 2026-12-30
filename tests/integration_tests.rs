use antigravity_rpc::config::{
    parse_duration_secs, Config, DiscordButton, Language, PrivacyLevel, TimerMode,
};
use antigravity_rpc::daemon::build_discord_activity_payload;
use antigravity_rpc::discord_ipc::{encode_frame, read_frame, OP_FRAME};
use antigravity_rpc::hook::{is_ignored_tool, parse_hook_payload};
use antigravity_rpc::installer::{install_hooks, is_hooks_installed, uninstall_hooks};
use antigravity_rpc::ipc_channel::{
    send_control_tcp, send_hook_event_tcp, IpcRequest, IpcResponse, LocalIpcServer,
};
use antigravity_rpc::privacy::{
    command_touches_ignored_path, is_ignored_path, render_status, sanitize_command,
    sanitize_filename, truncate_chars, truncate_discord_field, ActivityKind, HookEvent,
};
use antigravity_rpc::process_monitor::{matches_antigravity_process, parse_macos_ps_comm_line};
use serde_json::json;
use std::io::Cursor;
use std::time::Duration;

#[test]
fn test_utf8_safe_truncation_and_discord_byte_limits() {
    let ru = "Запускает длинную команду на русском языке для проверки";
    let t = truncate_chars(ru, 20);
    assert!(t.chars().count() <= 20);
    assert!(t.ends_with("..."));
    assert_eq!(truncate_chars("коротко", 20), "коротко");

    // Discord enforces <= 32 UTF-8 bytes on button labels (20 Cyrillic chars = 40 bytes!)
    let ru_label = "Открыть репозиторий проекта";
    let trunc_btn = truncate_discord_field(ru_label, 32);
    assert!(trunc_btn.len() <= 32);
    assert!(trunc_btn.ends_with("..."));

    // Discord also validates UTF-16 code units (emoji = 2 UTF-16 units & 4 UTF-8 bytes)
    let emojis = "🚀".repeat(20);
    let trunc_emoji = truncate_discord_field(&emojis, 32);
    assert!(trunc_emoji.len() <= 32);
    let utf16_len: usize = trunc_emoji.chars().map(char::len_utf16).sum();
    assert!(utf16_len <= 32);
}

#[test]
fn test_sanitize_filename_edge_cases() {
    assert_eq!(
        sanitize_filename("/home/vlad/secret_project/src/app.rs").as_deref(),
        Some("app.rs")
    );
    assert_eq!(
        sanitize_filename(r"C:\Users\Admin\Project\index.ts").as_deref(),
        Some("index.ts")
    );
    assert_eq!(
        sanitize_filename("/home/vlad/project/src/").as_deref(),
        Some("src")
    );
    assert_eq!(sanitize_filename(""), None);
    assert_eq!(sanitize_filename("."), None);
    assert_eq!(sanitize_filename(".."), None);
    assert_eq!(sanitize_filename("C:"), None);
    assert_eq!(sanitize_filename("C:\\"), None);
}

#[test]
fn test_sanitize_command_comprehensive_secret_redaction() {
    assert_eq!(
        sanitize_command("cargo test", "").as_deref(),
        Some("cargo test")
    );

    // Key=Value token
    let cmd1 = "curl -H 'Authorization: token=ghp_secret12345' https://api.github.com";
    let out1 = sanitize_command(cmd1, "").unwrap();
    assert!(!out1.contains("ghp_secret12345"));
    assert!(out1.contains("[redacted]"));

    // HTTP header with space after colon (`X-API-Key: secret`)
    let cmd_hdr = "curl -H \"X-API-Key: my_opaque_key_123\" https://api.example.com";
    let out_hdr = sanitize_command(cmd_hdr, "").unwrap();
    assert!(!out_hdr.contains("my_opaque_key_123"));

    // Unquoted `Password: hunter2` in toolSummary
    let out_sum = sanitize_command("echo", "Password: hunter2 for root@10.0.0.5").unwrap();
    assert!(!out_sum.contains("hunter2"));
    assert!(!out_sum.contains("10.0.0.5"));

    // Attached short flags (`-pMySecret`, `-uadmin:hunter2`)
    let cmd_short = "mysql -uroot -pMyS3cr3tPass db";
    let out_short = sanitize_command(cmd_short, "").unwrap();
    assert!(!out_short.contains("MyS3cr3tPass"));
    assert!(!out_short.contains("root"));

    // Multi-word quoted password
    let cmd_mw = "gpg --passphrase \"correct horse battery staple\" -d file.gpg";
    let out_mw = sanitize_command(cmd_mw, "").unwrap();
    assert!(!out_mw.contains("correct"));
    assert!(!out_mw.contains("horse"));
    assert!(!out_mw.contains("staple"));

    // Credential URL inside VAR=... and non-http schemes (socks5, amqp, rediss)
    let cmd_url = "DATABASE_URL=postgres://admin:topsecret@db.internal:5432/prod cargo run";
    let out_url = sanitize_command(cmd_url, "").unwrap();
    assert!(!out_url.contains("topsecret"));

    let cmd_socks = "curl --proxy socks5://admin:hunter2@1.2.3.4:1080 https://example.com";
    let out_socks = sanitize_command(cmd_socks, "").unwrap();
    assert!(!out_socks.contains("hunter2"));

    // Embedded secret prefix in env var & JWT
    let cmd_jwt = "GH=ghp_1234567890abcdef curl -H eyJhbGciOiJIUzI1NiJ9.payload.sig";
    let out_jwt = sanitize_command(cmd_jwt, "").unwrap();
    assert!(!out_jwt.contains("ghp_1234567890abcdef"));
    assert!(!out_jwt.contains("eyJhbGciOi"));

    // SCP user@host:/path
    let cmd_scp = "scp build.tar admin@prod.corp:/var/www/app";
    let out_scp = sanitize_command(cmd_scp, "").unwrap();
    assert!(!out_scp.contains("prod.corp"));
    assert!(out_scp.contains("[host]"));
}

#[test]
fn test_ignore_paths_comprehensive_matching() {
    let patterns = vec![
        ".env".to_string(),
        ".env.*".to_string(),
        "*secret*".to_string(),
        ".ssh".to_string(),
        "~/work/*".to_string(),
        "private/*".to_string(),
        "/home/vlad/corp".to_string(),
    ];

    assert!(is_ignored_path("/app/.env", &patterns));
    assert!(is_ignored_path("/app/.env.production", &patterns));
    assert!(is_ignored_path("\"/app/.env \"", &patterns));
    assert!(is_ignored_path("/app/my_SECRET_keys.json", &patterns));
    // Relative first-segment match (`secrets/app.rs` matches `*secret*`)
    assert!(is_ignored_path("secrets/app.rs", &patterns));
    // Directory segment match (`.ssh` matches `/home/user/.ssh/config` and trailing `/`)
    assert!(is_ignored_path("/home/user/.ssh/config", &patterns));
    assert!(is_ignored_path("/home/user/.ssh/", &patterns));
    // `~/` expanded on input path as well as pattern!
    assert!(is_ignored_path("~/work/plan.md", &patterns));
    // Relative glob with slash matches absolute path
    assert!(is_ignored_path(
        "/home/vlad/repos/private/notes.md",
        &patterns
    ));
    // Lexical `..` normalization
    assert!(is_ignored_path(
        "/home/vlad/public/../corp/file.rs",
        &patterns
    ));
    // Sibling prefix must NOT false-trigger
    assert!(!is_ignored_path(
        "/home/vlad/corporation/file.rs",
        &patterns
    ));
    assert!(!is_ignored_path("/home/vlad/public/main.rs", &patterns));

    // Shell operators, `@`-prefixed files, and docker volume colons
    assert!(command_touches_ignored_path("cat<.env", &patterns));
    assert!(command_touches_ignored_path(
        "cat .env|head -n 5",
        &patterns
    ));
    assert!(command_touches_ignored_path("cat .env&&echo ok", &patterns));
    assert!(command_touches_ignored_path(
        "curl -d @.env https://api.io",
        &patterns
    ));
    assert!(command_touches_ignored_path(
        "docker run -v /app/.env:/app/config img",
        &patterns
    ));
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
    assert!(ev.filename.is_none());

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
    assert!(ev_cmd.command_summary.is_none());
    let rendered_cmd = render_status(&ev_cmd, &cfg);
    assert_eq!(rendered_cmd.state, "Запускает команду");
    assert!(!rendered_cmd
        .details
        .as_deref()
        .unwrap_or("")
        .contains("Deploy secret"));
}

#[test]
fn test_privacy_strict_overrides_show_model_even_on_idle() {
    let mut cfg = Config::default();
    cfg.privacy.level = PrivacyLevel::Strict;
    cfg.privacy.show_model = Some(true);
    cfg.behavior.language = Language::En;

    // Even if a pre-existing Idle event carried a modelName, Strict mode MUST NOT render it!
    let idle_with_model = HookEvent {
        kind: ActivityKind::Idle,
        filename: None,
        command_summary: None,
        tool_name: None,
        subagent_role: None,
        model: Some("gemini-internal-pro".to_string()),
        sensitive_context: false,
    };
    let rendered = render_status(&idle_with_model, &cfg);
    assert!(!rendered.small_text.contains("gemini-internal-pro"));

    let edit_raw = json!({
        "toolCall": {
            "name": "edit_file",
            "args": { "Path": "/home/vlad/project/main.rs" }
        }
    });
    let ev = parse_hook_payload("PreToolUse", &edit_raw, &cfg).unwrap();
    assert_eq!(ev.kind, ActivityKind::Stealth);
    let rendered_active = render_status(&ev, &cfg);
    assert_eq!(rendered_active.state, "Working in Antigravity");
    assert_eq!(rendered_active.details.as_deref(), Some("Private session"));
}

#[test]
fn test_detailed_mode_cwd_and_subagent_and_fallback_redaction() {
    let mut cfg = Config::default();
    cfg.privacy.level = PrivacyLevel::Detailed;
    cfg.privacy
        .ignore_paths
        .push("/home/vlad/acme-corp/*".to_string());
    cfg.behavior.language = Language::En;

    // run_command with Cwd inside ignored path must hide toolSummary
    let cmd_cwd = json!({
        "toolCall": {
            "name": "run_command",
            "args": {
                "CommandLine": "cargo test",
                "Cwd": "/home/vlad/acme-corp/payments",
                "toolSummary": "Run payment engine tests"
            }
        }
    });
    let ev_cwd = parse_hook_payload("PreToolUse", &cmd_cwd, &cfg).unwrap();
    assert!(ev_cwd.sensitive_context);
    assert!(ev_cwd.command_summary.is_none());

    // edit_file with relative Path + sensitive Cwd must hide filename
    let rel_edit = json!({
        "toolCall": {
            "name": "edit_file",
            "args": {
                "Path": "main.rs",
                "Cwd": "/home/vlad/acme-corp/payments"
            }
        }
    });
    let ev_rel = parse_hook_payload("PreToolUse", &rel_edit, &cfg).unwrap();
    assert!(ev_rel.sensitive_context);
    assert!(ev_rel.filename.is_none());

    // subagent role containing SSH host is redacted
    let sub_raw = json!({
        "toolCall": {
            "name": "invoke_subagent",
            "args": { "Role": "Audit root@10.0.0.5 server" }
        }
    });
    let ev_sub = parse_hook_payload("PreToolUse", &sub_raw, &cfg).unwrap();
    assert!(!ev_sub
        .subagent_role
        .as_deref()
        .unwrap_or("")
        .contains("10.0.0.5"));

    // Detailed mode fallback when filename is missing
    let ev_no_file = HookEvent {
        kind: ActivityKind::Editing,
        filename: None,
        command_summary: None,
        tool_name: Some("edit_file".to_string()),
        subagent_role: None,
        model: None,
        sensitive_context: false,
    };
    let rendered = render_status(&ev_no_file, &cfg);
    assert_eq!(rendered.state, "Editing code");
    assert_eq!(rendered.details.as_deref(), Some("Writing code"));
}

#[test]
fn test_ignored_internal_tools_and_browser_subagent() {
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

    let browser_sub = json!({
        "toolCall": {
            "name": "invoke_subagent",
            "args": { "TypeName": "browser", "Role": "UI Verifier" }
        }
    });
    let ev = parse_hook_payload("PreToolUse", &browser_sub, &cfg).unwrap();
    assert_eq!(ev.kind, ActivityKind::Browser);
}

#[test]
fn test_process_monitor_matching_precision_across_platforms() {
    // True positives (Linux, Windows, macOS, AppImage, upgraded deleted exe, repo opened in workspace!)
    assert!(matches_antigravity_process(
        "antigravity-app",
        "/opt/Antigravity/antigravity-app",
        "/opt/Antigravity/antigravity-app /home/vlad/antigravity-discord-rpc"
    ));
    assert!(matches_antigravity_process(
        "agy",
        "/usr/bin/agy (deleted)",
        "agy chat"
    ));
    assert!(matches_antigravity_process(
        "Antigravity.exe",
        "Antigravity.exe",
        ""
    ));
    assert!(matches_antigravity_process(
        "Google Antigravity.exe",
        "Google Antigravity.exe",
        ""
    ));
    assert!(matches_antigravity_process(
        "antigravity-x86",
        "/tmp/.mount_AntigrABC123/antigravity-app",
        ""
    ));
    assert!(matches_antigravity_process(
        "language_server",
        "/home/vlad/.gemini/antigravity/bin/language_server_linux_x64",
        ""
    ));

    // macOS `ps -Ao pid=,comm=` with spaces in app bundle
    let mac_line = "  4821 /Applications/Google Antigravity.app/Contents/MacOS/Antigravity";
    let (pid, exe) = parse_macos_ps_comm_line(mac_line).unwrap();
    assert_eq!(pid, "4821");
    assert!(matches_antigravity_process("Antigravity", exe, ""));

    // macOS false-positive guard: vim opening a file in an `antigravity` directory only exposes `/usr/bin/vim` in `comm`
    let vim_line = "  5123 /usr/bin/vim";
    let (_, vim_exe) = parse_macos_ps_comm_line(vim_line).unwrap();
    assert!(!matches_antigravity_process("vim", vim_exe, ""));

    // True negatives (must NOT false-trigger)
    assert!(!matches_antigravity_process(
        "antigravity-rpc",
        "/home/vlad/.local/bin/antigravity-rpc",
        "antigravity-rpc daemon"
    ));
    assert!(!matches_antigravity_process(
        "antigravity-rpc.exe",
        "antigravity-rpc.exe",
        ""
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
fn test_parse_duration_strict_validation() {
    assert_eq!(parse_duration_secs("45").unwrap(), 45);
    assert_eq!(parse_duration_secs("30m").unwrap(), 1800);
    assert_eq!(parse_duration_secs("1h30m").unwrap(), 5400);
    assert_eq!(parse_duration_secs("1d2h3m4s").unwrap(), 93784);

    assert!(parse_duration_secs("0").is_err());
    assert!(parse_duration_secs("0m").is_err());
    assert!(parse_duration_secs("").is_err());
    assert!(parse_duration_secs("+30").is_err());
    assert!(parse_duration_secs("-5m").is_err());
    assert!(parse_duration_secs("h").is_err());
    // Trailing bare digits without unit must error instead of silently becoming seconds
    assert!(parse_duration_secs("1h30").is_err());
    // Duplicate units must error
    assert!(parse_duration_secs("1m2m").is_err());
    // Overflow / >365d must cleanly return Err
    assert!(parse_duration_secs("99999999999999999999").is_err());
    assert!(parse_duration_secs("999999999999999s").is_err());
    assert!(parse_duration_secs("9999d").is_err());
}

#[test]
fn test_discord_payload_builder_and_frame_codec() {
    let mut cfg = Config::default();
    cfg.behavior.language = Language::Ru;
    cfg.behavior.timer_mode = TimerMode::Task;
    cfg.discord.large_text = "  ".to_string(); // whitespace-only must be omitted
    cfg.discord.buttons = vec![
        DiscordButton {
            label: "Bad".to_string(),
            url: "ftp://invalid".to_string(), // filtered out BEFORE .take(2)
        },
        DiscordButton {
            label: "Открыть длинный русский заголовок кнопки".to_string(),
            url: "  https://github.com/zeroo011/antigravity-discord-rpc  ".to_string(),
        },
        DiscordButton {
            label: "Docs".to_string(),
            url: "https://example.com".to_string(),
        },
    ];

    let active_ev = HookEvent {
        kind: ActivityKind::Editing,
        filename: None,
        command_summary: None,
        tool_name: None,
        subagent_role: None,
        model: None,
        sensitive_context: false,
    };
    let rendered = render_status(&active_ev, &cfg);
    let payload = build_discord_activity_payload(&rendered, &cfg, 1000, 2000);
    assert_eq!(payload["timestamps"]["start"], 2000);
    assert!(payload["assets"].get("large_text").is_none());

    let btns = payload["buttons"].as_array().unwrap();
    assert_eq!(
        btns.len(),
        2,
        "Valid 2nd and 3rd buttons should both survive"
    );
    assert!(btns[0]["label"].as_str().unwrap().len() <= 32);
    assert_eq!(
        btns[0]["url"].as_str().unwrap(),
        "https://github.com/zeroo011/antigravity-discord-rpc"
    );

    // In TimerMode::Task, Idle must omit timestamps
    let idle_ev = HookEvent {
        kind: ActivityKind::Idle,
        filename: None,
        command_summary: None,
        tool_name: None,
        subagent_role: None,
        model: None,
        sensitive_context: false,
    };
    let rendered_idle = render_status(&idle_ev, &cfg);
    let idle_payload = build_discord_activity_payload(&rendered_idle, &cfg, 1000, 2000);
    assert!(idle_payload.get("timestamps").is_none());

    // Binary Discord frame roundtrip + corrupt JSON rejection
    let encoded = encode_frame(OP_FRAME, &payload).unwrap();
    let mut cursor = Cursor::new(encoded);
    let (op, decoded) = read_frame(&mut cursor).unwrap();
    assert_eq!(op, OP_FRAME);
    assert_eq!(decoded, payload);

    let mut bad_frame = Vec::new();
    bad_frame.extend_from_slice(&OP_FRAME.to_le_bytes());
    bad_frame.extend_from_slice(&3u32.to_le_bytes());
    bad_frame.extend_from_slice(b"{xx");
    assert!(read_frame(&mut Cursor::new(bad_frame)).is_err());
}

#[test]
fn test_example_config_is_valid_toml() {
    let example_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("config.example.toml");
    let parsed =
        Config::load_from_path(&example_path).expect("config.example.toml must parse cleanly");
    assert_eq!(parsed.privacy.level, PrivacyLevel::Balanced);
}

#[test]
fn test_config_roundtrip_and_hooks_install_preserves_existing() {
    let tmp = std::env::temp_dir().join(format!("ag_rpc_test_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp);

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

    // Corrupted hooks.json must NOT be clobbered
    let broken = "{ \"my-custom-hook\": { broken json }";
    std::fs::write(&hooks_file, broken).unwrap();
    assert!(install_hooks(&hooks_file, "/usr/local/bin/antigravity-rpc").is_err());
    assert_eq!(std::fs::read_to_string(&hooks_file).unwrap(), broken);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn test_local_ipc_tcp_roundtrip_and_stalled_client_ephemeral_port() {
    // Ephemeral port 0 avoids port collisions and env-var races across parallel tests
    let (server, rx) = LocalIpcServer::start_tcp_only(0).unwrap();
    let port = server.tcp_port().unwrap();
    assert!(port > 0);

    // Connect a stalled client that sends nothing
    let _stalled = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    std::thread::sleep(Duration::from_millis(650));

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

    // Request-response control call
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

    // Drop must cleanly stop and join listener thread without leaking
    drop(server);
}

#[cfg(unix)]
#[test]
fn test_unix_socket_drop_preserves_replaced_socket_inode_without_env_race() {
    let dir = std::env::temp_dir().join(format!("ag_rpc_sock_race_{}", std::process::id()));
    let sock = dir.join("rpc.sock");

    let (server1, _rx1) = LocalIpcServer::start_unix_at(sock.clone()).unwrap();
    assert!(sock.exists());

    // Simulate a replacement daemon binding a new socket at the exact same path
    let (server2, _rx2) = LocalIpcServer::start_unix_at(sock.clone()).unwrap();
    assert!(sock.exists());

    // Dropping the old server MUST NOT delete the new server's socket
    drop(server1);
    assert!(
        sock.exists(),
        "Dropping old LocalIpcServer must not unlink replacement socket"
    );

    drop(server2);
    assert!(!sock.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn test_unix_uid_always_available() {
    assert!(antigravity_rpc::config::current_uid().is_some());
}
