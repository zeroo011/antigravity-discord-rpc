use crate::config::{config_path, Config, TimerMode};
use crate::discord_ipc::{DiscordIpcClient, DiscordIpcError};
use crate::ipc_channel::{
    send_control, DaemonStatus, IncomingRequest, IpcRequest, IpcResponse, LocalIpcServer,
};
use crate::privacy::{
    render_status, strip_event_for_privacy, truncate_discord_field, ActivityKind, HookEvent,
    RenderedStatus,
};
use crate::process_monitor::is_antigravity_running;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn log_prefix(level: &str) -> String {
    if std::env::var_os("JOURNAL_STREAM").is_some() {
        format!("[{}]", level)
    } else {
        let secs = unix_timestamp().max(0) as u64;
        let h = (secs / 3600) % 24;
        let m = (secs / 60) % 60;
        let s = secs % 60;
        format!("[{:02}:{:02}:{:02}Z] [{}]", h, m, s, level)
    }
}

macro_rules! log_info {
    ($($arg:tt)*) => {
        eprintln!("{} {}", log_prefix("INFO"), format!($($arg)*));
    };
}

macro_rules! log_warn {
    ($($arg:tt)*) => {
        eprintln!("{} {}", log_prefix("WARN"), format!($($arg)*));
    };
}

macro_rules! log_debug {
    ($enabled:expr, $($arg:tt)*) => {
        if $enabled {
            eprintln!("{} {}", log_prefix("DEBUG"), format!($($arg)*));
        }
    };
}

fn idle_event() -> HookEvent {
    HookEvent {
        kind: ActivityKind::Idle,
        filename: None,
        command_summary: None,
        tool_name: None,
        subagent_role: None,
        model: None,
        sensitive_context: false,
    }
}

/// Pure Discord RPC payload builder (public for unit testing).
pub fn build_discord_activity_payload(
    rendered: &RenderedStatus,
    config: &Config,
    session_start_ts: i64,
    task_start_ts: i64,
) -> Value {
    let mut activity = serde_json::Map::new();

    let state = truncate_discord_field(&rendered.state, 128);
    if state.chars().count() >= 2 {
        activity.insert("state".to_string(), json!(state));
    }
    if let Some(raw_details) = &rendered.details {
        let details = truncate_discord_field(raw_details, 128);
        if details.chars().count() >= 2 {
            activity.insert("details".to_string(), json!(details));
        }
    }

    match config.behavior.timer_mode {
        TimerMode::Session => {
            activity.insert(
                "timestamps".to_string(),
                json!({ "start": session_start_ts }),
            );
        }
        TimerMode::Task => {
            if rendered.kind != ActivityKind::Idle {
                activity.insert("timestamps".to_string(), json!({ "start": task_start_ts }));
            }
        }
        TimerMode::Off => {}
    }

    // Assets (Discord enforces <= 256 bytes on image keys/URLs and 2..=128 bytes on hover texts)
    let mut assets = serde_json::Map::new();
    let large_image = truncate_discord_field(&config.discord.large_image, 256);
    if !large_image.is_empty() {
        assets.insert("large_image".to_string(), json!(large_image));
    }
    let large_text = truncate_discord_field(&config.discord.large_text, 128);
    if large_text.chars().count() >= 2 {
        assets.insert("large_text".to_string(), json!(large_text));
    }
    let small_image = truncate_discord_field(&rendered.small_icon, 256);
    if !small_image.is_empty() {
        assets.insert("small_image".to_string(), json!(small_image));
        let small_text = truncate_discord_field(&rendered.small_text, 128);
        if small_text.chars().count() >= 2 {
            assets.insert("small_text".to_string(), json!(small_text));
        }
    }
    if !assets.is_empty() {
        activity.insert("assets".to_string(), Value::Object(assets));
    }

    // Optional Discord RPC buttons (filter valid buttons BEFORE .take(2); max 32 UTF-8 bytes label, <= 512 bytes URL)
    if !config.discord.buttons.is_empty() {
        let btns: Vec<Value> = config
            .discord
            .buttons
            .iter()
            .filter_map(|b| {
                let label = truncate_discord_field(&b.label, 32);
                let url = b.url.trim();
                if label.is_empty()
                    || (!url.starts_with("http://") && !url.starts_with("https://"))
                    || url.len() > 512
                {
                    return None;
                }
                Some(json!({ "label": label, "url": url }))
            })
            .take(2)
            .collect();
        if !btns.is_empty() {
            activity.insert("buttons".to_string(), Value::Array(btns));
        }
    }

    Value::Object(activity)
}

pub struct RpcDaemon {
    config: Config,
    cli_client_id_override: Option<String>,
    config_mtime: Option<SystemTime>,
    debug: bool,
    discord: DiscordIpcClient,
    started_at: Instant,
    session_start_ts: i64,
    task_start_ts: i64,
    last_event_time: Instant,
    antigravity_running: bool,
    /// True while presence should be shown (running, or kept after exit when clear_on_antigravity_exit=false).
    presence_active: bool,
    /// None = active, Some(None) = indefinite pause, Some(Some(unix_ts)) = wall-clock timed pause.
    paused_until_ts: Option<Option<i64>>,
    current_event: HookEvent,
    current_rendered: RenderedStatus,
    pending_flush: bool,
    pending_force_flush: bool,
    pending_clear: bool,
    pending_reconnect: bool,
    last_discord_send: Option<Instant>,
    last_sent_payload: Option<Value>,
}

impl RpcDaemon {
    pub fn new(mut config: Config, debug: bool, cli_client_id_override: Option<String>) -> Self {
        if let Some(id) = &cli_client_id_override {
            config.discord.client_id = id.clone();
        }
        let client_id = config.discord.client_id.clone();
        let ev = idle_event();
        let rendered = render_status(&ev, &config);
        let now_ts = unix_timestamp();
        let mtime = std::fs::metadata(config_path())
            .and_then(|m| m.modified())
            .ok();

        Self {
            config,
            cli_client_id_override,
            config_mtime: mtime,
            debug,
            discord: DiscordIpcClient::new(client_id),
            started_at: Instant::now(),
            session_start_ts: now_ts,
            task_start_ts: now_ts,
            last_event_time: Instant::now(),
            antigravity_running: false,
            presence_active: false,
            paused_until_ts: None,
            current_event: ev,
            current_rendered: rendered,
            pending_flush: false,
            pending_force_flush: false,
            pending_clear: false,
            pending_reconnect: false,
            last_discord_send: None,
            last_sent_payload: None,
        }
    }

    fn is_paused(&self) -> bool {
        self.paused_until_ts.is_some()
    }

    fn pause_remaining_secs(&self) -> Option<u64> {
        match self.paused_until_ts {
            Some(Some(until_ts)) => Some(until_ts.saturating_sub(unix_timestamp()).max(0) as u64),
            _ => None,
        }
    }

    fn reset_to_idle(&mut self) {
        self.current_event = idle_event();
        self.current_rendered = render_status(&self.current_event, &self.config);
    }

    fn expire_idle_if_needed(&mut self) {
        let idle_timeout = Duration::from_secs(self.config.behavior.idle_timeout_secs);
        if self.current_event.kind != ActivityKind::Idle
            && self.last_event_time.elapsed() >= idle_timeout
        {
            self.reset_to_idle();
        }
    }

    fn flush_presence(&mut self, force: bool) {
        if self.is_paused() || !self.presence_active {
            self.pending_flush = false;
            self.pending_force_flush = false;
            return;
        }

        // Do not spin reconnecting on the 250ms debounce loop when Discord is offline;
        // defer cleanly to the dedicated 5-second reconnect timer.
        if !self.discord.is_connected() {
            self.pending_flush = true;
            if force {
                self.pending_force_flush = true;
            }
            return;
        }

        let debounce = Duration::from_millis(self.config.behavior.debounce_ms);
        if !force {
            if let Some(last) = self.last_discord_send {
                if last.elapsed() < debounce {
                    self.pending_flush = true;
                    return;
                }
            }
        }

        let payload = build_discord_activity_payload(
            &self.current_rendered,
            &self.config,
            self.session_start_ts,
            self.task_start_ts,
        );
        if !force
            && self.last_sent_payload.as_ref() == Some(&payload)
            && self.discord.is_connected()
        {
            self.pending_flush = false;
            self.pending_force_flush = false;
            log_debug!(self.debug, "Skipping duplicate presence update");
            return;
        }

        match self.discord.set_activity(Some(&payload)) {
            Ok(()) => {
                self.last_discord_send = Some(Instant::now());
                self.last_sent_payload = Some(payload);
                self.pending_flush = false;
                self.pending_force_flush = false;
                log_info!(
                    "Status -> {} | {}",
                    self.current_rendered.state,
                    self.current_rendered.details.as_deref().unwrap_or("-")
                );
            }
            Err(DiscordIpcError::RpcRejected(reason)) => {
                // Socket is healthy, payload was rejected by Discord — NEVER spin-retry the same payload!
                log_warn!("Discord rejected status payload: {}", reason);
                self.last_discord_send = Some(Instant::now());
                self.last_sent_payload = Some(payload);
                self.pending_flush = false;
                self.pending_force_flush = false;
            }
            Err(DiscordIpcError::Transport(e)) => {
                log_debug!(self.debug, "Discord update deferred (transport): {}", e);
                self.pending_flush = true;
            }
        }
    }

    fn clear_presence(&mut self) {
        self.pending_flush = false;
        self.pending_force_flush = false;
        self.pending_clear = false;
        self.last_sent_payload = None;
        if let Err(e) = self.discord.clear_activity() {
            log_debug!(self.debug, "Clear activity error: {}", e);
        }
    }

    fn handle_hook_event(&mut self, raw_event: HookEvent) {
        // Defense-in-depth: always re-enforce daemon privacy settings on incoming events
        let event = strip_event_for_privacy(raw_event, &self.config.privacy);
        log_debug!(self.debug, "Received hook event: {:?}", event);

        // Ignore late Stop/Idle hooks arriving after Antigravity already closed
        if !self.antigravity_running
            && !self.presence_active
            && event.kind == ActivityKind::Idle
            && !is_antigravity_running()
        {
            log_debug!(
                self.debug,
                "Ignoring late Idle hook while Antigravity is closed"
            );
            return;
        }

        let was_idle = self.current_event.kind == ActivityKind::Idle;
        let now_active = event.kind != ActivityKind::Idle;

        if !self.antigravity_running {
            self.antigravity_running = true;
            self.presence_active = true;
            let now_ts = unix_timestamp();
            self.session_start_ts = now_ts;
            self.task_start_ts = now_ts;
        } else if was_idle && now_active {
            self.task_start_ts = unix_timestamp();
        }

        self.last_event_time = Instant::now();
        self.current_rendered = render_status(&event, &self.config);
        self.current_event = event;

        if !self.is_paused() {
            self.pending_flush = true;
        }
    }

    fn reload_config(&mut self, reason: &str) -> Result<(), String> {
        let path = config_path();
        self.config_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();

        let mut new_cfg = if path.exists() {
            match Config::load_from_path(&path) {
                Ok(cfg) => cfg,
                Err(e) => {
                    log_warn!(
                        "Ignoring invalid config.toml ({}): {} — keeping previous settings",
                        reason,
                        e
                    );
                    return Err(format!("Invalid config.toml: {}", e));
                }
            }
        } else {
            Config::default()
        };
        new_cfg.apply_env_overrides();
        if let Some(id) = &self.cli_client_id_override {
            new_cfg.discord.client_id = id.clone();
        }

        let client_changed = new_cfg.discord.client_id != self.config.discord.client_id;
        let changed = new_cfg != self.config;
        self.config = new_cfg;

        if client_changed {
            log_info!(
                "Discord Client ID changed to {}. Scheduling reconnect...",
                self.config.discord.client_id
            );
            self.discord
                .set_client_id(self.config.discord.client_id.clone());
            self.last_sent_payload = None;
            self.pending_reconnect = true;
        }

        if changed {
            log_info!(
                "Reloaded config ({}) | privacy={} | lang={} | timer={}",
                reason,
                self.config.privacy.level,
                self.config.behavior.language,
                self.config.behavior.timer_mode
            );
            self.current_event =
                strip_event_for_privacy(self.current_event.clone(), &self.config.privacy);
            self.current_rendered = render_status(&self.current_event, &self.config);
            if !self.is_paused() && self.presence_active {
                self.pending_flush = true;
                self.pending_force_flush = true;
            }
        }
        Ok(())
    }

    fn check_config_file_mtime(&mut self) {
        let current_mtime = std::fs::metadata(config_path())
            .and_then(|m| m.modified())
            .ok();
        if current_mtime != self.config_mtime {
            let _ = self.reload_config("file modified");
        }
    }

    /// Processes a single IPC request and replies IMMEDIATELY before any blocking Discord I/O.
    fn handle_incoming(&mut self, msg: IncomingRequest, running: &Arc<AtomicBool>) {
        let resp = match msg.request {
            IpcRequest::HookEvent { event } => {
                self.handle_hook_event(event);
                None
            }
            IpcRequest::GetStatus => Some(IpcResponse::Status {
                data: DaemonStatus {
                    pid: std::process::id(),
                    version: env!("CARGO_PKG_VERSION").to_string(),
                    uptime_secs: self.started_at.elapsed().as_secs(),
                    discord_connected: self.discord.is_connected(),
                    discord_endpoint: self.discord.connected_path().map(str::to_string),
                    antigravity_running: self.antigravity_running,
                    paused: self.is_paused(),
                    pause_remaining_secs: self.pause_remaining_secs(),
                    privacy_level: self.config.privacy.level,
                    client_id: self.config.discord.client_id.clone(),
                    current_state: if self.is_paused() {
                        "paused".to_string()
                    } else if !self.presence_active {
                        "offline".to_string()
                    } else {
                        self.current_rendered.state.clone()
                    },
                    current_details: if self.is_paused() || !self.presence_active {
                        None
                    } else {
                        self.current_rendered.details.clone()
                    },
                },
            }),
            IpcRequest::ReloadConfig => match self.reload_config("CLI request") {
                Ok(()) => Some(IpcResponse::Ok {
                    message: Some("Configuration reloaded".to_string()),
                }),
                Err(e) => Some(IpcResponse::Error { message: e }),
            },
            IpcRequest::SetPrivacy { level } => {
                // Strictly load existing config.toml so a syntax error never gets silently wiped.
                match Config::load_file_strict() {
                    Ok(mut disk_cfg) => {
                        disk_cfg.privacy.level = level;
                        match disk_cfg.save() {
                            Ok(_) => {
                                let _ = self.reload_config("SetPrivacy IPC");
                                // Ensure requested level is active even if RPC_PRIVACY env var is set
                                self.config.privacy.level = level;
                                self.current_event = strip_event_for_privacy(
                                    self.current_event.clone(),
                                    &self.config.privacy,
                                );
                                self.current_rendered =
                                    render_status(&self.current_event, &self.config);
                                if !self.is_paused() && self.presence_active {
                                    self.pending_flush = true;
                                    self.pending_force_flush = true;
                                }
                                Some(IpcResponse::Ok {
                                    message: Some(format!("Privacy level set to '{}'", level)),
                                })
                            }
                            Err(e) => Some(IpcResponse::Error { message: e }),
                        }
                    }
                    Err(e) => Some(IpcResponse::Error { message: e }),
                }
            }
            IpcRequest::Pause { duration_secs } => {
                let until_ts = duration_secs.map(|s| {
                    let clamped = s.min(365 * 86_400) as i64;
                    unix_timestamp().saturating_add(clamped)
                });
                self.paused_until_ts = Some(until_ts);
                self.pending_flush = false;
                self.pending_force_flush = false;
                self.pending_clear = true;
                let note = match duration_secs {
                    Some(s) => format!("Paused Discord presence for {}s", s),
                    None => "Paused Discord presence".to_string(),
                };
                log_info!("{}", note);
                Some(IpcResponse::Ok {
                    message: Some(note),
                })
            }
            IpcRequest::Resume => {
                self.paused_until_ts = None;
                self.pending_clear = false;
                self.expire_idle_if_needed();
                log_info!("Resumed Discord presence");
                if self.presence_active {
                    self.pending_flush = true;
                    self.pending_force_flush = true;
                }
                Some(IpcResponse::Ok {
                    message: Some("Resumed Discord presence".to_string()),
                })
            }
            IpcRequest::Shutdown => {
                log_info!("Shutdown requested via IPC");
                running.store(false, Ordering::SeqCst);
                Some(IpcResponse::Ok {
                    message: Some("Shutting down daemon".to_string()),
                })
            }
        };

        if let (Some(tx), Some(reply)) = (msg.reply_tx, resp) {
            let _ = tx.send(reply);
        }
    }

    pub fn run(&mut self, replace_existing: bool) -> Result<(), String> {
        // Prevent duplicate competing daemons on the same machine
        if let Ok(IpcResponse::Status { data }) =
            send_control(&IpcRequest::GetStatus, self.config.behavior.ipc_port)
        {
            if replace_existing {
                log_info!(
                    "Replacing existing antigravity-rpc daemon (PID {})...",
                    data.pid
                );
                let _ = send_control(&IpcRequest::Shutdown, self.config.behavior.ipc_port);
                for _ in 0..30 {
                    std::thread::sleep(Duration::from_millis(100));
                    if send_control(&IpcRequest::GetStatus, self.config.behavior.ipc_port).is_err()
                    {
                        break;
                    }
                }
            } else {
                return Err(format!(
                    "Another antigravity-rpc daemon is already running (PID {}). Use `antigravity-rpc restart`, `antigravity-rpc stop`, or `antigravity-rpc daemon --replace`.",
                    data.pid
                ));
            }
        }

        let running = Arc::new(AtomicBool::new(true));
        {
            let r = Arc::clone(&running);
            let _ = ctrlc::set_handler(move || {
                r.store(false, Ordering::SeqCst);
            });
        }

        let (server, rx) = LocalIpcServer::start(self.config.behavior.ipc_port)?;
        log_info!(
            "Antigravity Discord RPC v{} started (privacy={}, lang={}, client_id={})",
            env!("CARGO_PKG_VERSION"),
            self.config.privacy.level,
            self.config.behavior.language,
            self.config.discord.client_id
        );

        self.antigravity_running = is_antigravity_running();
        self.presence_active = self.antigravity_running;
        match self.discord.connect() {
            Ok(endpoint) => {
                log_info!("Connected to Discord IPC: {}", endpoint);
                if self.presence_active {
                    self.flush_presence(true);
                } else {
                    log_info!("Antigravity is not running yet. Waiting for launch...");
                    self.clear_presence();
                }
            }
            Err(e) => {
                log_info!("Discord not connected yet ({}). Will auto-reconnect.", e);
            }
        }

        let mut last_periodic_check = Instant::now();
        let mut last_reconnect_attempt = Instant::now();
        let mut last_wall_time = SystemTime::now();

        while running.load(Ordering::SeqCst) {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(msg) => self.handle_incoming(msg, &running),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }

            // Exit immediately after Shutdown or SIGTERM/SIGINT without running another tick
            if !running.load(Ordering::SeqCst) {
                break;
            }

            // Execute deferred Discord I/O after IPC replies have already been sent
            if self.pending_reconnect {
                self.pending_reconnect = false;
                if let Ok(endpoint) = self.discord.connect() {
                    log_info!("Reconnected to Discord IPC: {}", endpoint);
                }
            }
            if self.pending_clear {
                self.clear_presence();
            }

            let now = Instant::now();
            let now_wall = SystemTime::now();

            // Detect real system suspend/resume (>60s forward OR >60s backward jump; ignores tiny NTP steps)
            let wall_jumped = match now_wall.duration_since(last_wall_time) {
                Ok(delta) => delta > Duration::from_secs(60),
                Err(e) => e.duration() > Duration::from_secs(60),
            };
            if wall_jumped {
                log_info!(
                    "Detected system resume from sleep or large clock jump; resetting session state"
                );
                self.last_event_time = now;
                let now_ts = unix_timestamp();
                self.session_start_ts = now_ts;
                self.task_start_ts = now_ts;
                self.reset_to_idle();
                self.discord.close();
                self.last_sent_payload = None;
                // Force immediate process check on next lines
                last_periodic_check = now
                    .checked_sub(Duration::from_secs(10))
                    .unwrap_or(last_periodic_check);
                last_reconnect_attempt = now
                    .checked_sub(Duration::from_secs(10))
                    .unwrap_or(last_reconnect_attempt);
            }
            last_wall_time = now_wall;

            // Check timed pause expiration using wall-clock time
            if let Some(Some(until_ts)) = self.paused_until_ts {
                if unix_timestamp() >= until_ts {
                    self.paused_until_ts = None;
                    self.expire_idle_if_needed();
                    log_info!("Timed pause expired; resuming Discord presence");
                    if self.presence_active {
                        self.pending_flush = true;
                        self.pending_force_flush = true;
                    }
                }
            }

            // Flush debounced or forced update when Discord is connected
            if self.pending_flush && self.discord.is_connected() {
                let force = self.pending_force_flush;
                self.flush_presence(force);
            }

            // Periodic checks every 3 seconds: Discord liveness, process monitor, idle timeout, config hot-reload
            if now.duration_since(last_periodic_check) >= Duration::from_secs(3) {
                last_periodic_check = now;
                self.check_config_file_mtime();

                // Detect Discord restarts/exits even when Idle or in Strict mode
                if self.discord.is_connected() && !self.discord.poll_connection() {
                    log_info!("Discord IPC connection closed; will reconnect automatically.");
                    self.last_sent_payload = None;
                }

                let alive = is_antigravity_running();
                if self.antigravity_running && !alive {
                    self.antigravity_running = false;
                    self.reset_to_idle();
                    if self.config.behavior.clear_on_antigravity_exit {
                        self.presence_active = false;
                        log_info!("Antigravity exited. Clearing Discord status...");
                        self.clear_presence();
                    } else if !self.is_paused() {
                        log_info!("Antigravity exited (clear_on_antigravity_exit=false). Switching to Idle.");
                        self.flush_presence(true);
                    }
                } else if !self.antigravity_running && alive {
                    log_info!("Antigravity detected. Activating Discord status...");
                    self.antigravity_running = true;
                    self.presence_active = true;
                    let now_ts = unix_timestamp();
                    self.session_start_ts = now_ts;
                    self.task_start_ts = now_ts;
                    self.last_event_time = now;
                    self.reset_to_idle();
                    if !self.is_paused() {
                        self.flush_presence(true);
                    }
                } else if self.presence_active && !self.is_paused() {
                    let idle_timeout = Duration::from_secs(self.config.behavior.idle_timeout_secs);
                    if self.current_event.kind != ActivityKind::Idle
                        && now.duration_since(self.last_event_time) >= idle_timeout
                    {
                        log_info!(
                            "Idle timeout ({}s) reached. Switching to idle.",
                            self.config.behavior.idle_timeout_secs
                        );
                        self.reset_to_idle();
                        self.flush_presence(true);
                    }
                }
            }

            // Reconnect to Discord every 5 seconds if disconnected
            if !self.discord.is_connected()
                && now.duration_since(last_reconnect_attempt) >= Duration::from_secs(5)
            {
                last_reconnect_attempt = now;
                if let Ok(endpoint) = self.discord.connect() {
                    log_info!("Reconnected to Discord IPC: {}", endpoint);
                    if self.presence_active && !self.is_paused() {
                        self.flush_presence(true);
                    } else {
                        self.clear_presence();
                    }
                }
            }
        }

        // Release local IPC server & threads IMMEDIATELY before Discord clear I/O so `--replace`
        // never hits EADDRINUSE / WSAEADDRINUSE while Discord is slow.
        log_info!("Stopping daemon and clearing Discord status...");
        drop(server);
        drop(rx);
        self.clear_presence();
        self.discord.close();
        Ok(())
    }

    pub fn send_test_presence(&mut self) -> Result<(), String> {
        let endpoint = self.discord.connect()?;
        log_info!("Connected to Discord IPC: {}", endpoint);
        let test_event = HookEvent {
            kind: ActivityKind::Thinking,
            filename: None,
            command_summary: None,
            tool_name: None,
            subagent_role: None,
            model: None,
            sensitive_context: false,
        };
        let rendered = render_status(&test_event, &self.config);
        let payload = build_discord_activity_payload(
            &rendered,
            &self.config,
            self.session_start_ts,
            self.task_start_ts,
        );
        self.discord
            .set_activity(Some(&payload))
            .map_err(|e| e.to_string())?;
        println!(
            "Successfully updated Discord status ({} | {})! Holding for 5 seconds...",
            rendered.state,
            rendered.details.as_deref().unwrap_or("-")
        );
        std::thread::sleep(Duration::from_secs(5));
        self.clear_presence();
        self.discord.close();
        Ok(())
    }
}
