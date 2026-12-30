use crate::config::{home_dir, Config, Language, PrivacyConfig, PrivacyLevel};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActivityKind {
    Thinking,
    Editing,
    Reading,
    Terminal,
    Research,
    Browser,
    Subagent,
    Idle,
    Stealth,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookEvent {
    pub kind: ActivityKind,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub command_summary: Option<String>,
    #[serde(default)]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub subagent_role: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// True if a sensitive/ignored path was matched in the hook.
    #[serde(default)]
    pub sensitive_context: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedStatus {
    pub kind: ActivityKind,
    pub state: String,
    pub details: Option<String>,
    pub small_icon: String,
    pub small_text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectivePrivacy {
    pub level: PrivacyLevel,
    pub show_filename: bool,
    pub show_command_summary: bool,
    pub show_tool_name: bool,
    pub show_subagent_role: bool,
    pub show_model: bool,
}

impl EffectivePrivacy {
    pub fn from_config(cfg: &PrivacyConfig) -> Self {
        // Strict mode unconditionally disables all detail flags (including on Idle).
        if cfg.level == PrivacyLevel::Strict {
            return Self {
                level: PrivacyLevel::Strict,
                show_filename: false,
                show_command_summary: false,
                show_tool_name: false,
                show_subagent_role: false,
                show_model: false,
            };
        }

        let (def_file, def_cmd, def_tool, def_role, def_model) = match cfg.level {
            PrivacyLevel::Strict => unreachable!(),
            PrivacyLevel::Balanced => (false, false, false, false, false),
            PrivacyLevel::Detailed => (true, true, true, true, false),
        };
        Self {
            level: cfg.level,
            show_filename: cfg.show_filename.unwrap_or(def_file),
            show_command_summary: cfg.show_command_summary.unwrap_or(def_cmd),
            show_tool_name: cfg.show_tool_name.unwrap_or(def_tool),
            show_subagent_role: cfg.show_subagent_role.unwrap_or(def_role),
            show_model: cfg.show_model.unwrap_or(def_model),
        }
    }
}

/// Safely truncates a UTF-8 string to at most `max_chars` Unicode scalar values.
pub fn truncate_chars(input: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut chars = input.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars > 3 {
        let mut trimmed: String = collected.chars().take(max_chars - 3).collect();
        trimmed.push_str("...");
        trimmed
    } else {
        collected
    }
}

/// Truncates a string so it fits within BOTH `max_bytes` UTF-8 bytes AND `max_bytes` UTF-16 code units,
/// matching Discord RPC validation limits for Cyrillic, CJK, and emoji strings.
pub fn truncate_discord_field(input: &str, max_bytes: usize) -> String {
    let trimmed = input.trim();
    if max_bytes == 0 || trimmed.is_empty() {
        return String::new();
    }
    let utf16_len: usize = trimmed.chars().map(char::len_utf16).sum();
    if trimmed.len() <= max_bytes && utf16_len <= max_bytes {
        return trimmed.to_string();
    }

    let use_ellipsis = max_bytes > 3;
    let budget = if use_ellipsis {
        max_bytes - 3
    } else {
        max_bytes
    };

    let mut out = String::new();
    let mut bytes_used = 0usize;
    let mut utf16_used = 0usize;
    for ch in trimmed.chars() {
        let cb = ch.len_utf8();
        let cu = ch.len_utf16();
        if bytes_used + cb > budget || utf16_used + cu > budget {
            break;
        }
        out.push(ch);
        bytes_used += cb;
        utf16_used += cu;
    }
    if use_ellipsis {
        out.push_str("...");
    }
    out
}

/// Extracts only the basename of a path to prevent directory leakage.
/// Handles trailing slashes and ignores meaningless `.`, `..`, and bare Windows drives (`C:`).
pub fn sanitize_filename(filepath: &str) -> Option<String> {
    let clean = filepath
        .trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .trim();
    if clean.is_empty() {
        return None;
    }
    let normalized = clean.replace('\\', "/");
    let without_trailing = normalized.trim_end_matches('/');
    if without_trailing.is_empty() {
        return None;
    }
    let base = without_trailing.rsplit('/').next().unwrap_or("").trim();
    if base.is_empty()
        || base == "."
        || base == ".."
        || (base.len() == 2
            && base.as_bytes()[0].is_ascii_alphabetic()
            && base.as_bytes()[1] == b':')
    {
        None
    } else {
        Some(base.to_string())
    }
}

/// Lexically normalizes `.` and `..` segments in a slash-normalized path.
fn normalize_lexical_path(path: &str) -> String {
    let leading_slash = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => continue,
            ".." => {
                if !parts.is_empty() && *parts.last().unwrap() != ".." {
                    parts.pop();
                } else if !leading_slash {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    if leading_slash {
        format!("/{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

/// Quote-aware shell tokenizer keeping `"multi word"` and `'multi word'` intact as single tokens.
pub fn tokenize_shell(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escaped = true;
            current.push(ch);
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            current.push(ch);
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
            current.push(ch);
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Checks if a file path, command token, or quoted expression matches any `ignore_paths` pattern.
pub fn is_ignored_path(filepath: &str, ignore_patterns: &[String]) -> bool {
    if filepath.trim().is_empty() || ignore_patterns.is_empty() {
        return false;
    }

    let cleaned = filepath
        .trim()
        .trim_matches([
            '"', '\'', '`', ';', ',', '(', ')', '[', ']', '<', '>', '|', '&',
        ])
        .trim()
        .trim_start_matches('@')
        .trim();
    if cleaned.is_empty() {
        return false;
    }

    if is_ignored_path_single(cleaned, ignore_patterns) {
        return true;
    }

    // Handle tokens like `--env-file=.env` or `CONFIG="/home/user/secret.yaml"`
    if let Some((_, rhs)) = cleaned.split_once('=') {
        let rhs_clean = rhs.trim().trim_matches(['"', '\'', '`']).trim();
        if !rhs_clean.is_empty() && is_ignored_path_single(rhs_clean, ignore_patterns) {
            return true;
        }
    }

    // Handle shell operators glued to paths (`cat<.env`, `cat .env|head`, `docker -v /app/.env:/cfg`)
    for piece in cleaned.split(['<', '>', '|', '&', ';']) {
        let p = piece
            .trim()
            .trim_matches(['"', '\'', '`', '(', ')', '$'])
            .trim_start_matches('@')
            .trim();
        if p.is_empty() || p == cleaned {
            continue;
        }
        if is_ignored_path_single(p, ignore_patterns) {
            return true;
        }
    }

    // Handle docker/scp colon-separated volume/path pairs like `/app/.env:/app/config`
    // (skip Windows drive letter `C:/...` by only splitting on colons after index 1)
    if cleaned.len() > 2 {
        for (idx, ch) in cleaned.char_indices() {
            if ch == ':' && idx > 1 {
                let left = cleaned[..idx].trim();
                let right = cleaned[idx + 1..].trim();
                if (!left.is_empty() && is_ignored_path_single(left, ignore_patterns))
                    || (!right.is_empty() && is_ignored_path_single(right, ignore_patterns))
                {
                    return true;
                }
            }
        }
    }

    false
}

/// Checks an entire command line or summary string against `ignore_paths` using quote-aware tokenization.
pub fn command_touches_ignored_path(text: &str, ignore_patterns: &[String]) -> bool {
    if text.trim().is_empty() || ignore_patterns.is_empty() {
        return false;
    }
    if is_ignored_path(text, ignore_patterns) {
        return true;
    }
    tokenize_shell(text)
        .iter()
        .any(|tok| is_ignored_path(tok, ignore_patterns))
}

fn expand_tilde_and_home(path_l: &str, home_l: &str) -> String {
    let home_trimmed = home_l.trim_end_matches('/');
    if let Some(rest) = path_l.strip_prefix("~/") {
        format!("{}/{}", home_trimmed, rest)
    } else if path_l == "~" {
        home_trimmed.to_string()
    } else if let Some(rest) = path_l.strip_prefix("$home/") {
        format!("{}/{}", home_trimmed, rest)
    } else if let Some(rest) = path_l.strip_prefix("${home}/") {
        format!("{}/{}", home_trimmed, rest)
    } else {
        path_l.to_string()
    }
}

fn is_ignored_path_single(cleaned: &str, ignore_patterns: &[String]) -> bool {
    let home = home_dir()
        .to_string_lossy()
        .replace('\\', "/")
        .to_lowercase();

    let raw_norm = cleaned.replace('\\', "/").to_lowercase();
    let expanded = expand_tilde_and_home(&raw_norm, &home);
    let normalized_path = normalize_lexical_path(&expanded);
    let without_trailing = normalized_path.trim_end_matches('/');
    let basename = without_trailing.rsplit('/').next().unwrap_or("");

    for raw_pattern in ignore_patterns {
        let pat_raw = raw_pattern.trim().replace('\\', "/").to_lowercase();
        if pat_raw.is_empty() {
            continue;
        }
        let pat = normalize_lexical_path(&expand_tilde_and_home(&pat_raw, &home));
        let trimmed_pat = pat.trim_end_matches('/');
        if trimmed_pat.is_empty() {
            continue;
        }

        if trimmed_pat.contains('/') {
            let abs_pat = trimmed_pat.starts_with('/')
                || (trimmed_pat.len() >= 2 && trimmed_pat.as_bytes()[1] == b':');
            if glob_match(trimmed_pat, without_trailing)
                || without_trailing == trimmed_pat
                || without_trailing.starts_with(&format!("{}/", trimmed_pat))
                || (!abs_pat
                    && (glob_match(&format!("*/{}", trimmed_pat), without_trailing)
                        || glob_match(&format!("*/{}/*", trimmed_pat), without_trailing)
                        || glob_match(&format!("{}/*", trimmed_pat), without_trailing)))
            {
                return true;
            }
        } else {
            // Slashless pattern (e.g. `.env*`, `*secret*`, `.ssh`, `*.key`):
            // match basename, full normalized path, OR any individual directory/file segment.
            if glob_match(trimmed_pat, basename)
                || glob_match(trimmed_pat, without_trailing)
                || without_trailing
                    .split('/')
                    .filter(|s| !s.is_empty())
                    .any(|seg| glob_match(trimmed_pat, seg))
            {
                return true;
            }
        }
    }
    false
}

/// Lightweight `*` and `?` wildcard matcher (O(|p| * |t|), no catastrophic backtracking).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_idx, mut match_idx) = (None, 0usize);

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(si) = star_idx {
            pi = si + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Redacts sensitive tokens, passwords, URLs with credentials, JWTs, headers, and SSH targets
/// from shell commands and tool summaries.
pub fn sanitize_command(cmd: &str, summary: &str) -> Option<String> {
    let summary_trimmed = summary.trim();
    if !summary_trimmed.is_empty() {
        return redact_sensitive_text(summary_trimmed, 48);
    }

    let first_line = cmd.trim().lines().next().unwrap_or("").trim();
    if first_line.is_empty() {
        return None;
    }

    redact_sensitive_text(first_line, 48)
}

pub fn redact_sensitive_text(input: &str, max_chars: usize) -> Option<String> {
    const SENSITIVE_KEYS: &[&str] = &[
        "token",
        "key",
        "password",
        "passwd",
        "passphrase",
        "pwd",
        "secret",
        "auth",
        "credential",
        "bearer",
        "cookie",
        "session",
        "jwt",
        "dsn",
        "private",
        "proxy-user",
        "proxy_user",
        "database_url",
        "redis_url",
        "mongo_uri",
        "mongodb_uri",
    ];
    const SECRET_PREFIXES: &[&str] = &[
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "github_pat_",
        "sk-",
        "sk_",
        "aiza",
        "akia",
        "xoxb-",
        "xoxp-",
        "glpat-",
        "eyj", // Base64 JSON Web Token prefix
    ];
    const REDACT_NEXT_FLAGS: &[&str] = &[
        "-p",
        "-u",
        "-a",
        "-b",
        "--password",
        "--passwd",
        "--passphrase",
        "--token",
        "--api-key",
        "--apikey",
        "--secret",
        "--auth",
        "--user",
        "--proxy-user",
        "--cookie",
        "bearer",
        "basic",
        "bot",
        "token",
        "apikey",
        "secret",
        "password",
        "passphrase",
    ];

    let words = tokenize_shell(input);
    if words.is_empty() {
        return None;
    }

    let mut out = Vec::with_capacity(words.len());
    let mut redact_next = false;

    for w in words {
        let stripped = w
            .trim_matches(|c| c == '"' || c == '\'' || c == ',' || c == ';')
            .trim();
        let lower = stripped.to_lowercase();

        if redact_next {
            out.push("[redacted]".to_string());
            redact_next = false;
            continue;
        }

        if REDACT_NEXT_FLAGS.contains(&lower.as_str()) {
            out.push(w);
            redact_next = true;
            continue;
        }

        // Attached short flags carrying secrets directly (e.g. -pMySecret, -uadmin:pass, -apass, -bsid=1)
        if (lower.starts_with("-p")
            || lower.starts_with("-u")
            || lower.starts_with("-a")
            || lower.starts_with("-b"))
            && stripped.len() > 2
            && !stripped.starts_with("--")
        {
            out.push(format!("{}[redacted]", &stripped[..2]));
            continue;
        }

        // Any URL containing embedded credentials (`scheme://user:pass@host`), including inside `VAR=url`
        if contains_credentialed_url(&lower) {
            if let Some((lhs, _)) = stripped.split_once('=') {
                out.push(format!("{}=[redacted-url]", lhs));
            } else {
                out.push("[redacted-url]".to_string());
            }
            continue;
        }

        // Known secret token prefixes anywhere inside sub-parts (e.g. `GH=ghp_...`, `?k=AIza...`, `"eyJ..."`)
        if contains_secret_prefix(&lower, SECRET_PREFIXES) {
            out.push("[redacted]".to_string());
            continue;
        }

        // Quoted header or Key: Value / Key=Value containing a sensitive keyword (or --user=...)
        let is_sensitive_kv = (stripped.contains('=') || stripped.contains(':'))
            && (SENSITIVE_KEYS.iter().any(|k| lower.contains(k))
                || lower.starts_with("--user=")
                || lower.starts_with("-u="));
        if is_sensitive_kv {
            // If token ends with `:` or `=` (e.g. `"X-API-Key:` or `Password:`), the secret is the NEXT token!
            if stripped.ends_with(':') || stripped.ends_with('=') {
                redact_next = true;
            }
            out.push("[redacted]".to_string());
            continue;
        }

        // SSH / SCP user@host or user@host:/path target
        if is_user_at_host(stripped) {
            out.push("[host]".to_string());
            continue;
        }

        out.push(w);
    }

    let joined = out.join(" ");
    Some(truncate_chars(&joined, max_chars))
}

fn contains_credentialed_url(lower: &str) -> bool {
    if let Some(scheme_pos) = lower.find("://") {
        let after_scheme = &lower[scheme_pos + 3..];
        let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
        return authority.contains('@');
    }
    false
}

fn contains_secret_prefix(lower: &str, prefixes: &[&str]) -> bool {
    for part in lower.split(['=', ':', '?', '&', ',', '"', '\'', '{', '}', '[', ']', ' ']) {
        if part.len() < 8 {
            continue;
        }
        if prefixes.iter().any(|p| part.starts_with(p)) {
            return true;
        }
    }
    false
}

fn is_user_at_host(token: &str) -> bool {
    let Some((user, rest)) = token.split_once('@') else {
        return false;
    };
    if user.is_empty() || rest.is_empty() || user.contains('/') || user.contains(':') {
        return false;
    }
    // Host portion before optional `:/path` (scp/rsync)
    let host = rest.split(':').next().unwrap_or("");
    !host.is_empty() && !host.contains('/')
}

/// Strips details from a `HookEvent` according to privacy policy (used both in hook and daemon).
pub fn strip_event_for_privacy(mut event: HookEvent, cfg: &PrivacyConfig) -> HookEvent {
    let eff = EffectivePrivacy::from_config(cfg);

    if event.sensitive_context || eff.level == PrivacyLevel::Strict {
        event.filename = None;
        event.command_summary = None;
        event.tool_name = None;
        event.subagent_role = None;
        event.model = None;
        if eff.level == PrivacyLevel::Strict && event.kind != ActivityKind::Idle {
            event.kind = ActivityKind::Stealth;
        }
        return event;
    }

    if !eff.show_filename {
        event.filename = None;
    }
    if !eff.show_command_summary {
        event.command_summary = None;
    }
    if !eff.show_tool_name {
        event.tool_name = None;
    }
    if !eff.show_subagent_role {
        event.subagent_role = None;
    }
    if !eff.show_model {
        event.model = None;
    }
    event
}

/// Renders a `HookEvent` into Discord Rich Presence strings, enforcing privacy & byte-length rules.
pub fn render_status(event: &HookEvent, cfg: &Config) -> RenderedStatus {
    let eff = EffectivePrivacy::from_config(&cfg.privacy);
    let lang = cfg.behavior.language;
    let icons = &cfg.discord.small_icons;
    let texts = &cfg.texts;

    // Strict mode -> completely hide what the agent is doing
    if eff.level == PrivacyLevel::Strict && event.kind != ActivityKind::Idle {
        let state = cfg
            .privacy
            .stealth_state
            .clone()
            .unwrap_or_else(|| match lang {
                Language::Ru => "Работает в Antigravity".to_string(),
                Language::En => "Working in Antigravity".to_string(),
            });
        let details = cfg.privacy.stealth_details.clone().or_else(|| match lang {
            Language::Ru => Some("Приватная сессия".to_string()),
            Language::En => Some("Private session".to_string()),
        });
        let s = truncate_discord_field(&state, 128);
        return RenderedStatus {
            kind: ActivityKind::Stealth,
            state: s.clone(),
            details: details.map(|d| truncate_discord_field(&d, 128)),
            small_icon: icons.thinking.clone(),
            small_text: s,
        };
    }

    let allow_details = !event.sensitive_context;

    let (state, details, icon) = match event.kind {
        ActivityKind::Stealth => {
            let s = cfg
                .privacy
                .stealth_state
                .clone()
                .unwrap_or_else(|| match lang {
                    Language::Ru => "Работает в Antigravity".to_string(),
                    Language::En => "Working in Antigravity".to_string(),
                });
            let d = cfg.privacy.stealth_details.clone().or_else(|| match lang {
                Language::Ru => Some("Приватная сессия".to_string()),
                Language::En => Some("Private session".to_string()),
            });
            (s, d, icons.thinking.clone())
        }
        ActivityKind::Thinking => {
            let s = texts.thinking_state.clone().unwrap_or_else(|| match lang {
                Language::Ru => "Вайбкодит".to_string(),
                Language::En => "Vibecoding".to_string(),
            });
            let d = if allow_details && eff.show_tool_name {
                event.tool_name.as_ref().map(|tool| match lang {
                    Language::Ru => format!("Инструмент: {}", truncate_chars(tool, 30)),
                    Language::En => format!("Tool: {}", truncate_chars(tool, 30)),
                })
            } else {
                None
            }
            .or_else(|| texts.thinking_details.clone())
            .or_else(|| match lang {
                Language::Ru => Some("Работает с AI-агентом".to_string()),
                Language::En => Some("Working with AI agent".to_string()),
            });
            (s, d, icons.thinking.clone())
        }
        ActivityKind::Editing => {
            let s = texts.editing_state.clone().unwrap_or_else(|| match lang {
                Language::Ru => "Редактирует код".to_string(),
                Language::En => "Editing code".to_string(),
            });
            let d = if allow_details && eff.show_filename {
                event.filename.as_ref().map(|f| match lang {
                    Language::Ru => format!("Файл: {}", truncate_chars(f, 48)),
                    Language::En => format!("File: {}", truncate_chars(f, 48)),
                })
            } else {
                None
            }
            .or_else(|| texts.editing_details.clone())
            .or_else(|| match lang {
                Language::Ru => Some("Вносит изменения".to_string()),
                Language::En => Some("Writing code".to_string()),
            });
            (s, d, icons.coding.clone())
        }
        ActivityKind::Reading => {
            let s = texts.reading_state.clone().unwrap_or_else(|| match lang {
                Language::Ru => "Анализирует проект".to_string(),
                Language::En => "Exploring codebase".to_string(),
            });
            let d = if allow_details && eff.show_filename {
                event.filename.as_ref().map(|f| match lang {
                    Language::Ru => format!("Файл: {}", truncate_chars(f, 48)),
                    Language::En => format!("File: {}", truncate_chars(f, 48)),
                })
            } else {
                None
            }
            .or_else(|| texts.reading_details.clone())
            .or_else(|| match lang {
                Language::Ru => Some("Изучает код".to_string()),
                Language::En => Some("Reading source files".to_string()),
            });
            (s, d, icons.coding.clone())
        }
        ActivityKind::Terminal => {
            let s = texts.terminal_state.clone().unwrap_or_else(|| match lang {
                Language::Ru => "Запускает команду".to_string(),
                Language::En => "Running command".to_string(),
            });
            let d = if allow_details && eff.show_command_summary {
                event.command_summary.clone()
            } else {
                None
            }
            .or_else(|| texts.terminal_details.clone())
            .or_else(|| match lang {
                Language::Ru => Some("Выполняет задачу в терминале".to_string()),
                Language::En => Some("Executing in terminal".to_string()),
            });
            (s, d, icons.terminal.clone())
        }
        ActivityKind::Research => {
            let s = texts.research_state.clone().unwrap_or_else(|| match lang {
                Language::Ru => "Ищет информацию".to_string(),
                Language::En => "Researching".to_string(),
            });
            let d = texts.research_details.clone().or_else(|| match lang {
                Language::Ru => Some("Поиск и документация".to_string()),
                Language::En => Some("Searching docs & web".to_string()),
            });
            (s, d, icons.research.clone())
        }
        ActivityKind::Browser => {
            let s = texts.browser_state.clone().unwrap_or_else(|| match lang {
                Language::Ru => "Тестирует в браузере".to_string(),
                Language::En => "Testing in browser".to_string(),
            });
            let d = texts.browser_details.clone().or_else(|| match lang {
                Language::Ru => Some("Проверка веб-интерфейса".to_string()),
                Language::En => Some("Inspecting web app".to_string()),
            });
            (s, d, icons.browser.clone())
        }
        ActivityKind::Subagent => {
            let s = texts.subagent_state.clone().unwrap_or_else(|| match lang {
                Language::Ru => "Координирует агентов".to_string(),
                Language::En => "Orchestrating agents".to_string(),
            });
            let d = if allow_details && eff.show_subagent_role {
                event.subagent_role.as_ref().map(|r| match lang {
                    Language::Ru => format!("Роль: {}", truncate_chars(r, 40)),
                    Language::En => format!("Role: {}", truncate_chars(r, 40)),
                })
            } else {
                None
            }
            .or_else(|| texts.subagent_details.clone())
            .or_else(|| match lang {
                Language::Ru => Some("Параллельная работа".to_string()),
                Language::En => Some("Multi-agent task".to_string()),
            });
            (s, d, icons.thinking.clone())
        }
        ActivityKind::Idle => {
            let s = texts.idle_state.clone().unwrap_or_else(|| match lang {
                Language::Ru => "В режиме ожидания".to_string(),
                Language::En => "Idle".to_string(),
            });
            let d = texts.idle_details.clone().or_else(|| match lang {
                Language::Ru => Some("Готов к новым задачам".to_string()),
                Language::En => Some("Ready for the next task".to_string()),
            });
            (s, d, icons.idle.clone())
        }
    };

    let small_text = if allow_details && eff.show_model {
        if let Some(model) = &event.model {
            if !model.trim().is_empty() {
                format!("{} • {}", state, model.trim())
            } else {
                state.clone()
            }
        } else {
            state.clone()
        }
    } else {
        state.clone()
    };

    RenderedStatus {
        kind: event.kind,
        state: truncate_discord_field(&state, 128),
        details: details.map(|d| truncate_discord_field(&d, 128)),
        small_icon: icon,
        small_text: truncate_discord_field(&small_text, 128),
    }
}
