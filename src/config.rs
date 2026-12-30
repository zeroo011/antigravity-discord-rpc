use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Default fallback Discord Application Client ID.
/// Users can replace this anytime with their own Discord Developer Portal App ID
/// via `antigravity-rpc config set client-id <ID>` or `config.toml`.
pub const DEFAULT_CLIENT_ID: &str = "383226320970055681";
pub const DEFAULT_IPC_PORT: u16 = 39184;
pub const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 120;
pub const DEFAULT_DEBOUNCE_MS: u64 = 2000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrivacyLevel {
    /// Hide everything: never show files, commands, tools, or even activity switching.
    /// Shows a single neutral active status + idle status.
    Strict,
    /// Show high-level activity category (e.g., "Editing code", "Running command"),
    /// but hide filenames, command summaries, topics, tool names, and subagent roles.
    #[default]
    Balanced,
    /// Show activity category plus sanitized filename (basename only) and redacted command summary.
    /// Paths matching `ignore_paths` still fall back to redacted mode.
    Detailed,
}

impl std::fmt::Display for PrivacyLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Strict => write!(f, "strict"),
            Self::Balanced => write!(f, "balanced"),
            Self::Detailed => write!(f, "detailed"),
        }
    }
}

impl std::str::FromStr for PrivacyLevel {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_lowercase().as_str() {
            "strict" | "stealth" | "private" | "max" => Ok(Self::Strict),
            "balanced" | "activity" | "medium" | "default" => Ok(Self::Balanced),
            "detailed" | "full" | "off" => Ok(Self::Detailed),
            other => Err(format!(
                "Unknown privacy level '{}'. Expected: strict, balanced, or detailed",
                other
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Ru,
    En,
}

impl std::fmt::Display for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ru => write!(f, "ru"),
            Self::En => write!(f, "en"),
        }
    }
}

impl std::str::FromStr for Language {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_lowercase().as_str() {
            "ru" | "rus" | "russian" => Ok(Self::Ru),
            "en" | "eng" | "english" => Ok(Self::En),
            other => Err(format!("Unknown language '{}'. Expected: ru or en", other)),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimerMode {
    /// Continuous timer for the whole Antigravity session.
    #[default]
    Session,
    /// Timer resets for each active task and hides while idle.
    Task,
    /// Do not display elapsed timer in Discord.
    Off,
}

impl std::fmt::Display for TimerMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Session => write!(f, "session"),
            Self::Task => write!(f, "task"),
            Self::Off => write!(f, "off"),
        }
    }
}

impl std::str::FromStr for TimerMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_lowercase().as_str() {
            "session" => Ok(Self::Session),
            "task" | "active" => Ok(Self::Task),
            "off" | "none" | "disabled" => Ok(Self::Off),
            other => Err(format!(
                "Unknown timer mode '{}'. Expected: session, task, or off",
                other
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordButton {
    pub label: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SmallIconsConfig {
    pub thinking: String,
    pub coding: String,
    pub terminal: String,
    pub research: String,
    pub browser: String,
    pub idle: String,
}

impl Default for SmallIconsConfig {
    fn default() -> Self {
        Self {
            thinking: "thinking".to_string(),
            coding: "coding".to_string(),
            terminal: "terminal".to_string(),
            research: "thinking".to_string(),
            browser: "coding".to_string(),
            idle: "idle".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscordConfig {
    pub client_id: String,
    pub large_image: String,
    pub large_text: String,
    pub small_icons: SmallIconsConfig,
    pub buttons: Vec<DiscordButton>,
}

impl Default for DiscordConfig {
    fn default() -> Self {
        Self {
            client_id: DEFAULT_CLIENT_ID.to_string(),
            large_image: "antigravity_logo".to_string(),
            large_text: "Google Antigravity".to_string(),
            small_icons: SmallIconsConfig::default(),
            buttons: Vec::new(),
        }
    }
}

impl DiscordConfig {
    pub fn is_default_client_id(&self) -> bool {
        self.client_id.trim() == DEFAULT_CLIENT_ID || self.client_id.trim().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrivacyConfig {
    pub level: PrivacyLevel,
    /// Optional explicit overrides (None = inherit from `level`).
    pub show_filename: Option<bool>,
    pub show_command_summary: Option<bool>,
    pub show_tool_name: Option<bool>,
    pub show_subagent_role: Option<bool>,
    pub show_model: Option<bool>,
    /// File/path globs that always trigger redaction even in `detailed` mode.
    pub ignore_paths: Vec<String>,
    /// Optional custom status line in `strict` mode.
    pub stealth_state: Option<String>,
    pub stealth_details: Option<String>,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            level: PrivacyLevel::Balanced,
            show_filename: None,
            show_command_summary: None,
            show_tool_name: None,
            show_subagent_role: None,
            show_model: None,
            ignore_paths: vec![
                ".env".to_string(),
                ".env.*".to_string(),
                "*secret*".to_string(),
                "*credential*".to_string(),
                "*password*".to_string(),
                "*.pem".to_string(),
                "*.key".to_string(),
                "*id_rsa*".to_string(),
                "*id_ed25519*".to_string(),
            ],
            stealth_state: None,
            stealth_details: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BehaviorConfig {
    pub language: Language,
    pub idle_timeout_secs: u64,
    pub debounce_ms: u64,
    pub timer_mode: TimerMode,
    pub clear_on_antigravity_exit: bool,
    pub ipc_port: u16,
}

impl Default for BehaviorConfig {
    fn default() -> Self {
        Self {
            language: Language::Ru,
            idle_timeout_secs: DEFAULT_IDLE_TIMEOUT_SECS,
            debounce_ms: DEFAULT_DEBOUNCE_MS,
            timer_mode: TimerMode::Session,
            clear_on_antigravity_exit: true,
            ipc_port: DEFAULT_IPC_PORT,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomTexts {
    pub thinking_state: Option<String>,
    pub thinking_details: Option<String>,
    pub editing_state: Option<String>,
    pub editing_details: Option<String>,
    pub reading_state: Option<String>,
    pub reading_details: Option<String>,
    pub terminal_state: Option<String>,
    pub terminal_details: Option<String>,
    pub research_state: Option<String>,
    pub research_details: Option<String>,
    pub browser_state: Option<String>,
    pub browser_details: Option<String>,
    pub subagent_state: Option<String>,
    pub subagent_details: Option<String>,
    pub idle_state: Option<String>,
    pub idle_details: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub discord: DiscordConfig,
    pub privacy: PrivacyConfig,
    pub behavior: BehaviorConfig,
    pub texts: CustomTexts,
}

/// Writes bytes atomically using a temporary sibling file + rename so concurrent readers
/// (such as fast hook processes) never observe a half-written or truncated file.
pub fn atomic_write(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create directory {:?}: {}", parent, e))?;
    }
    let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    let tmp_path = path.with_file_name(format!(".{}.tmp.{}", file_name, std::process::id()));
    fs::write(&tmp_path, content)
        .map_err(|e| format!("Failed to write temp file {:?}: {}", tmp_path, e))?;

    match fs::rename(&tmp_path, path) {
        Ok(()) => Ok(()),
        Err(rename_err) => {
            // On Windows, rename over an existing file can fail if a reader holds a handle briefly.
            let fallback = fs::write(path, content);
            let _ = fs::remove_file(&tmp_path);
            fallback.map_err(|e| {
                format!(
                    "Failed to write {:?} (rename err: {}, fallback err: {})",
                    path, rename_err, e
                )
            })
        }
    }
}

/// Parses human durations like "30m", "1h", "1h30m", "90s", or plain seconds.
/// Rejects zero and caps at 365 days (31_536_000s) to prevent overflow/panics.
pub fn parse_duration_secs(input: &str) -> Result<u64, String> {
    const MAX_PAUSE_SECS: u64 = 365 * 86_400;
    let s = input.trim().to_lowercase();
    if s.is_empty() {
        return Err("Duration cannot be empty".to_string());
    }
    if let Ok(plain_secs) = s.parse::<u64>() {
        if plain_secs == 0 {
            return Err("Duration must be greater than 0".to_string());
        }
        if plain_secs > MAX_PAUSE_SECS {
            return Err(
                "Duration exceeds maximum of 365 days (omit duration to pause indefinitely)"
                    .to_string(),
            );
        }
        return Ok(plain_secs);
    }

    let mut total: u64 = 0;
    let mut num = String::new();
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            num.push(ch);
        } else {
            let val: u64 = num
                .parse()
                .map_err(|_| format!("Invalid duration '{}'. Examples: 30m, 1h, 90s", input))?;
            num.clear();
            let mult: u64 = match ch {
                's' => 1,
                'm' => 60,
                'h' => 3600,
                'd' => 86400,
                _ => {
                    return Err(format!(
                        "Unknown duration unit '{}' in '{}'. Use s, m, h, or d",
                        ch, input
                    ))
                }
            };
            total = total.saturating_add(val.saturating_mul(mult));
        }
    }
    if !num.is_empty() {
        let val: u64 = num
            .parse()
            .map_err(|_| format!("Invalid duration '{}'", input))?;
        total = total.saturating_add(val);
    }
    if total == 0 {
        return Err("Duration must be greater than 0".to_string());
    }
    if total > MAX_PAUSE_SECS {
        return Err(
            "Duration exceeds maximum of 365 days (omit duration to pause indefinitely)"
                .to_string(),
        );
    }
    Ok(total)
}

impl Config {
    /// Loads effective runtime configuration (config.toml + environment variable overrides).
    pub fn load() -> Self {
        let mut cfg = Self::load_file_or_default();
        cfg.apply_env_overrides();
        cfg
    }

    /// Loads config.toml directly without applying temporary environment variable overrides.
    /// Use this for read-modify-write config edits so env vars aren't persisted to disk.
    pub fn load_file_or_default() -> Self {
        let path = config_path();
        Self::load_from_path(&path).unwrap_or_default()
    }

    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path).map_err(|e| e.to_string())?;
        toml::from_str(&raw).map_err(|e| e.to_string())
    }

    pub fn save(&self) -> Result<PathBuf, String> {
        let path = config_path();
        self.save_to_path(&path)?;
        Ok(path)
    }

    pub fn save_to_path(&self, path: &Path) -> Result<(), String> {
        let body = toml::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize config: {}", e))?;
        let header = "# Antigravity Discord RPC configuration\n\
                      # Edit anytime — the running daemon reloads changes automatically.\n\
                      # Privacy levels: strict | balanced | detailed\n\
                      # Timer modes:    session | task | off\n\
                      # Languages:      ru | en\n\n";
        atomic_write(path, &format!("{}{}", header, body))
    }

    pub fn apply_env_overrides(&mut self) {
        if let Ok(val) = env::var("DISCORD_CLIENT_ID") {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                self.discord.client_id = trimmed.to_string();
            }
        }
        if let Ok(val) = env::var("RPC_PRIVACY") {
            if let Ok(level) = val.parse::<PrivacyLevel>() {
                self.privacy.level = level;
            }
        }
        if let Ok(val) = env::var("RPC_IDLE_TIMEOUT") {
            if let Ok(secs) = val.trim().parse::<u64>() {
                self.behavior.idle_timeout_secs = secs;
            }
        }
        if let Ok(val) = env::var("RPC_IPC_PORT") {
            if let Ok(port) = val.trim().parse::<u16>() {
                self.behavior.ipc_port = port;
            }
        }
        if let Ok(val) = env::var("RPC_LANG") {
            if let Ok(lang) = val.parse::<Language>() {
                self.behavior.language = lang;
            }
        }
    }
}

pub fn home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(profile) = env::var("USERPROFILE") {
            if !profile.trim().is_empty() {
                return PathBuf::from(profile);
            }
        }
        if let (Ok(drive), Ok(path)) = (env::var("HOMEDRIVE"), env::var("HOMEPATH")) {
            let combined = format!("{}{}", drive, path);
            if !combined.trim().is_empty() {
                return PathBuf::from(combined);
            }
        }
    }
    if let Ok(home) = env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home);
        }
    }
    PathBuf::from(".")
}

pub fn config_path() -> PathBuf {
    if let Ok(custom) = env::var("ANTIGRAVITY_RPC_CONFIG") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom.trim());
        }
    }

    #[cfg(windows)]
    {
        if let Ok(appdata) = env::var("APPDATA") {
            return PathBuf::from(appdata)
                .join("antigravity-rpc")
                .join("config.toml");
        }
    }

    #[cfg(not(windows))]
    {
        if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
            if !xdg.trim().is_empty() {
                return PathBuf::from(xdg)
                    .join("antigravity-rpc")
                    .join("config.toml");
            }
        }
    }

    home_dir()
        .join(".config")
        .join("antigravity-rpc")
        .join("config.toml")
}

#[cfg(unix)]
pub fn current_uid() -> Option<u32> {
    extern "C" {
        fn getuid() -> u32;
    }
    // SAFETY: POSIX `getuid()` is always safe to call and never fails.
    Some(unsafe { getuid() })
}

#[cfg(unix)]
pub fn unix_socket_path() -> PathBuf {
    if let Ok(custom) = env::var("ANTIGRAVITY_RPC_SOCKET") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom.trim());
        }
    }

    // On macOS, $TMPDIR differs between LaunchAgents, GUI apps, and terminal shells,
    // so use a deterministic per-user socket path in /tmp (mode 0600).
    #[cfg(target_os = "macos")]
    {
        if let Some(uid) = current_uid() {
            return PathBuf::from(format!("/tmp/antigravity_discord_rpc_{}.sock", uid));
        }
        PathBuf::from("/tmp/antigravity_discord_rpc.sock")
    }

    #[cfg(not(target_os = "macos"))]
    {
        if let Ok(runtime) = env::var("XDG_RUNTIME_DIR") {
            let p = PathBuf::from(&runtime);
            if p.exists() {
                return p.join("antigravity_discord_rpc.sock");
            }
        }
        if let Some(uid) = current_uid() {
            let run_user = PathBuf::from(format!("/run/user/{}", uid));
            if run_user.exists() {
                return run_user.join("antigravity_discord_rpc.sock");
            }
        }
        env::temp_dir().join("antigravity_discord_rpc.sock")
    }
}
