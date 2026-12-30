use crate::config::{config_path, Config, TimerMode};
use crate::discord_ipc::DiscordIpcClient;
use crate::ipc_channel::{
    send_control, DaemonStatus, IncomingRequest, IpcRequest, IpcResponse, LocalIpcServer,
};
use crate::privacy::{render_status, truncate_chars, ActivityKind, HookEvent, RenderedStatus};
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

macro_rules! log_debug {
    ($enabled:expr, $($arg:tt)*) => {
        if $enabled {
            eprintln!("{} {}", log_prefix("DEBUG"), format!($($arg)*));
        }
    };
}

pub struct RpcDaemon {
    config: Config,
    config_mtime: Option<SystemTime>,
    debug: bool,
    discord: DiscordIpcClient,
    started_at: Instant,
    session_start_ts: i64,
    task_start_ts: i64,
    last_event_time: Instant,
    antigravity_running: bool,
    /// None = active, Some(None) = indefinite pause, Some(Some(unix_ts)) = wall-clock timed pause.
    paused_until_ts: Option<Option<i64>>,
    current_event: HookEvent,
    current_rendered: RenderedStatus,
    pending_flush: bool,
    last_discord_send: Option<Instant>,
    last_sent_payload: Option<Value>,
}

impl RpcDaemon {
    pub fn new(config: Config, debug: bool) -> Self {
        let client_id = config.discord.client_id.clone();
        let idle_event = HookEvent {
            kind: ActivityKind::Idle,
            filename: None,
            command_summary: None,
            tool_name: None,
            subagent_role: None,
            model: None,
            sensitive_context: false,
        };
        let rendered = render_status(&idle_event, &config);
        let now_ts = unix_timestamp();
        let mtime = std::fs::metadata(config_path())
            .and_then(|m| m.modified())
            .ok();

        Self {
            config,
            config_mtime: mtime,
            debug,
            discord: DiscordIpcClient::new(client_id),
            started_at: Instant::now(),
            session_start_ts: now_ts,
            task_start_ts: now_ts,
            last_event_time: Instant::now(),
            antigravity_running: false,
            paused_until_ts: None,
            current_event: idle_event,
            current_rendered: rendered,
            pending_flush: false,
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

    fn build_discord_payload(&self, rendered: &RenderedStatus) -> Value {
        let mut activity = serde_json::Map::new();

        // Discord requires state/details to be >= 2 chars when present
        if rendered.state.chars().count() >= 2 {
            activity.insert("state".to_string(), json!(rendered.state));
        }
        if let Some(details) = &rendered.details {
            if details.chars().count() >= 2 {
                activity.insert("details".to_string(), json!(details));
            }
        }

        // Timestamps according to TimerMode
        match self.config.behavior.timer_mode {
            TimerMode::Session => {
                activity.insert(
                    "timestamps".to_string(),
                    json!({ "start": self.session_start_ts }),
                );
            }
            TimerMode::Task => {
                if rendered.kind != ActivityKind::Idle {
                    activity.insert(
                        "timestamps".to_string(),
                        json!({ "start": self.task_start_ts }),
                    );
                }
            }
            TimerMode::Off => {}
        }

        // Assets
        let mut assets = serde_json::Map::new();
        if !self.config.discord.large_image.trim().is_empty() {
            assets.insert(
                "large_image".to_string(),
                json!(self.config.discord.large_image),
            );
        }
        if self.config.discord.large_text.chars().count() >= 2 {
            assets.insert(
                "large_text".to_string(),
                json!(self.config.discord.large_text),
            );
        }
        if !rendered.small_icon.trim().is_empty() {
            assets.insert("small_image".to_string(), json!(rendered.small_icon));
            if rendered.small_text.chars().count() >= 2 {
                assets.insert("small_text".to_string(), json!(rendered.small_text));
            }
        }
        if !assets.is_empty() {
            activity.insert("assets".to_string(), Value::Object(assets));
        }

        // Optional Discord RPC buttons (max 2; Discord enforces label <= 32 chars and URL <= 512 chars)
        if !self.config.discord.buttons.is_empty() {
            let btns: Vec<Value> = self
                .config
                .discord
                .buttons
                .iter()
                .take(2)
                .filter(|b| {
                    !b.label.trim().is_empty()
                        && (b.url.starts_with("http://") || b.url.starts_with("https://"))
                        && b.url.len() <= 512
                })
                .map(|b| {
                    json!({
                        "label": truncate_chars(b.label.trim(), 32),
                        "url": b.url.trim(),
                    })
                })
                .collect();
            if !btns.is_empty() {
                activity.insert("buttons".to_string(), Value::Array(btns));
            }
        }

        Value::Object(activity)
    }

    fn flush_presence(&mut self, force: bool) {
        if self.is_paused() || !self.antigravity_running {
            self.pending_flush = false;
            return;
        }

        // Do not spin reconnecting on the 250ms debounce loop when Discord is offline;
        // defer cleanly to the dedicated 5-second reconnect timer.
        if !self.discord.is_connected() {
            self.pending_flush = true;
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

        let payload = self.build_discord_payload(&self.current_rendered);
        if !force
            && self.last_sent_payload.as_ref() == Some(&payload)
            && self.discord.is_connected()
        {
            self.pending_flush = false;
            log_debug!(self.debug, "Skipping duplicate presence update");
            return;
        }

        match self.discord.set_activity(Some(&payload)) {
            Ok(()) => {
                self.last_discord_send = Some(Instant::now());
                self.last_sent_payload = Some(payload);
                self.pending_flush = false;
                log_info!(
                    "Status -> {} | {}",
                    self.current_rendered.state,
                    self.current_rendered.details.as_deref().unwrap_or("-")
                );
            }
            Err(e) => {
                log_debug!(self.debug, "Discord update deferred: {}", e);
                self.pending_flush = true;
            }
        }
    }

    fn clear_presence(&mut self) {
        self.pending_flush = false;
        self.last_sent_payload = None;
        if let Err(e) = self.discord.clear_activity() {
            log_debug!(self.debug, "Clear activity error: {}", e);
        }
    }

    fn handle_hook_event(&mut self, event: HookEvent) {
        log_debug!(self.debug, "Received hook event: {:?}", event);
        let was_idle = self.current_event.kind == ActivityKind::Idle;
        let now_active = event.kind != ActivityKind::Idle;

        if !self.antigravity_running {
            self.antigravity_running = true;
            self.session_start_ts = unix_timestamp();
        }
        if was_idle && now_active {
            self.task_start_ts = unix_timestamp();
        }

        self.last_event_time = Instant::now();
        self.current_rendered = render_status(&event, &self.config);
        self.current_event = event;

        if !self.is_paused() {
            self.flush_presence(false);
        }
    }

    fn reload_config(&mut self, reason: &str) {
        let path = config_path();
        self.config_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();

        let mut new_cfg = if path.exists() {
            match Config::load_from_path(&path) {
                Ok(cfg) => cfg,
                Err(e) => {
                    eprintln!(
                        "{} Ignoring invalid config.toml ({}): {} — keeping previous settings",
                        log_prefix("WARN"),
                        reason,
                        e
                    );
                    return;
                }
            }
        } else {
            Config::default()
        };
        new_cfg.apply_env_overrides();

        let client_changed = new_cfg.discord.client_id != self.config.discord.client_id;
        let changed = new_cfg != self.config;
        self.config = new_cfg;

        if client_changed {
            log_info!(
                "Discord Client ID changed to {}. Reconnecting...",
                self.config.discord.client_id
            );
            self.discord
                .set_client_id(self.config.discord.client_id.clone());
            self.last_sent_payload = None;
            let _ = self.discord.connect();
        }

        if changed {
            log_info!(
                "Reloaded config ({}) | privacy={} | lang={} | timer={}",
                reason,
                self.config.privacy.level,
                self.config.behavior.language,
                self.config.behavior.timer_mode
            );
            self.current_rendered = render_status(&self.current_event, &self.config);
            if !self.is_paused() && self.antigravity_running {
                self.flush_presence(true);
            }
        }
    }

    fn check_config_file_mtime(&mut self) {
        let current_mtime = std::fs::metadata(config_path())
            .and_then(|m| m.modified())
            .ok();
        if current_mtime != self.config_mtime {
            self.reload_config("file modified");
        }
    }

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
                    } else if !self.antigravity_running {
                        "offline".to_string()
                    } else {
                        self.current_rendered.state.clone()
                    },
                    current_details: if self.is_paused() || !self.antigravity_running {
                        None
                    } else {
                        self.current_rendered.details.clone()
                    },
                },
            }),
            IpcRequest::ReloadConfig => {
                self.reload_config("CLI request");
                Some(IpcResponse::Ok {
                    message: Some("Configuration reloaded".to_string()),
                })
            }
            IpcRequest::SetPrivacy { level } => {
                // Persist only the privacy change to config.toml without baking temporary env overrides.
                let mut disk_cfg = Config::load_file_or_default();
                disk_cfg.privacy.level = level;
                let save_res = disk_cfg.save();
                self.config.privacy.level = level;
                self.config_mtime = std::fs::metadata(config_path())
                    .and_then(|m| m.modified())
                    .ok();
                self.current_rendered = render_status(&self.current_event, &self.config);
                if !self.is_paused() && self.antigravity_running {
                    self.flush_presence(true);
                }
                match save_res {
                    Ok(_) => Some(IpcResponse::Ok {
                        message: Some(format!("Privacy level set to '{}'", level)),
                    }),
                    Err(e) => Some(IpcResponse::Error { message: e }),
                }
            }
            IpcRequest::Pause { duration_secs } => {
                let until_ts = duration_secs.map(|s| {
                    let clamped = s.min(365 * 86_400) as i64;
                    unix_timestamp().saturating_add(clamped)
                });
                self.paused_until_ts = Some(until_ts);
                self.clear_presence();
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
                log_info!("Resumed Discord presence");
                if self.antigravity_running {
                    self.flush_presence(true);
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
                // Wait cleanly (up to 3s) for the previous daemon to finish clearing Discord and release IPC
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

        let (_server, rx) = LocalIpcServer::start(self.config.behavior.ipc_port)?;
        log_info!(
            "Antigravity Discord RPC v{} started (privacy={}, lang={}, client_id={})",
            env!("CARGO_PKG_VERSION"),
            self.config.privacy.level,
            self.config.behavior.language,
            self.config.discord.client_id
        );

        self.antigravity_running = is_antigravity_running();
        match self.discord.connect() {
            Ok(endpoint) => {
                log_info!("Connected to Discord IPC: {}", endpoint);
                if self.antigravity_running {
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

            let now = Instant::now();
            let now_wall = SystemTime::now();

            // Detect system suspend/resume using wall-clock jump (Instant/CLOCK_MONOTONIC pauses during sleep on Linux/macOS)
            let wall_jumped = match now_wall.duration_since(last_wall_time) {
                Ok(delta) => delta > Duration::from_secs(60),
                Err(_) => true,
            };
            if wall_jumped {
                log_info!(
                    "Detected system resume from sleep or clock jump; resetting session state"
                );
                self.last_event_time = now;
                self.session_start_ts = unix_timestamp();
                self.task_start_ts = unix_timestamp();
                self.discord.close();
                self.last_sent_payload = None;
            }
            last_wall_time = now_wall;

            // Check timed pause expiration using wall-clock time so sleep/suspend is respected accurately
            if let Some(Some(until_ts)) = self.paused_until_ts {
                if unix_timestamp() >= until_ts {
                    self.paused_until_ts = None;
                    log_info!("Timed pause expired; resuming Discord presence");
                    if self.antigravity_running {
                        self.flush_presence(true);
                    }
                }
            }

            // Flush debounced update once debounce window has elapsed (only when Discord is connected)
            if self.pending_flush && self.discord.is_connected() {
                self.flush_presence(false);
            }

            // Periodic checks every 3 seconds: process liveness, idle timeout, config hot-reload
            if now.duration_since(last_periodic_check) >= Duration::from_secs(3) {
                last_periodic_check = now;
                self.check_config_file_mtime();

                let alive = is_antigravity_running();
                if self.antigravity_running && !alive {
                    self.antigravity_running = false;
                    if self.config.behavior.clear_on_antigravity_exit {
                        log_info!("Antigravity exited. Clearing Discord status...");
                        self.clear_presence();
                    }
                } else if !self.antigravity_running && alive {
                    log_info!("Antigravity detected. Activating Discord status...");
                    self.antigravity_running = true;
                    self.session_start_ts = unix_timestamp();
                    self.task_start_ts = unix_timestamp();
                    self.last_event_time = now;
                    self.current_event = HookEvent {
                        kind: ActivityKind::Idle,
                        filename: None,
                        command_summary: None,
                        tool_name: None,
                        subagent_role: None,
                        model: None,
                        sensitive_context: false,
                    };
                    self.current_rendered = render_status(&self.current_event, &self.config);
                    if !self.is_paused() {
                        self.flush_presence(true);
                    }
                } else if alive && !self.is_paused() {
                    let idle_timeout = Duration::from_secs(self.config.behavior.idle_timeout_secs);
                    if self.current_event.kind != ActivityKind::Idle
                        && now.duration_since(self.last_event_time) >= idle_timeout
                    {
                        log_info!(
                            "Idle timeout ({}s) reached. Switching to idle.",
                            self.config.behavior.idle_timeout_secs
                        );
                        self.current_event = HookEvent {
                            kind: ActivityKind::Idle,
                            filename: None,
                            command_summary: None,
                            tool_name: None,
                            subagent_role: None,
                            model: None,
                            sensitive_context: false,
                        };
                        self.current_rendered = render_status(&self.current_event, &self.config);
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
                    // Only restore activity if Antigravity is actually running and not paused!
                    if self.antigravity_running && !self.is_paused() {
                        self.flush_presence(true);
                    } else {
                        self.clear_presence();
                    }
                }
            }
        }

        log_info!("Stopping daemon and clearing Discord status...");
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
        let payload = self.build_discord_payload(&rendered);
        self.discord.set_activity(Some(&payload))?;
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
