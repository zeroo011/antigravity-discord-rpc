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
        let (def_file, def_cmd, def_tool, def_role, def_model) = match cfg.level {
            PrivacyLevel::Strict => (false, false, false, false, false),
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

/// Extracts only the basename of a path to prevent directory leakage.
pub fn sanitize_filename(filepath: &str) -> Option<String> {
    let clean = filepath.trim().trim_matches(|c| c == '"' || c == '\'');
    if clean.is_empty() {
        return None;
    }
    let normalized = clean.replace('\\', "/");
    let base = normalized.rsplit('/').next().unwrap_or("").trim();
    if base.is_empty() {
        None
    } else {
        Some(base.to_string())
    }
}

/// Checks if a file path or shell token matches any user-configured `ignore_paths` glob patterns.
/// Strips surrounding quotes/shell punctuation and also inspects the RHS of `flag=path` tokens.
pub fn is_ignored_path(filepath: &str, ignore_patterns: &[String]) -> bool {
    if filepath.trim().is_empty() || ignore_patterns.is_empty() {
        return false;
    }

    let cleaned = filepath
        .trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | '`' | ';' | ',' | '(' | ')' | '[' | ']'));
    if cleaned.is_empty() {
        return false;
    }

    if is_ignored_path_single(cleaned, ignore_patterns) {
        return true;
    }

    // Handle tokens like `--env-file=.env` or `CONFIG=/home/user/secret.yaml`
    if let Some((_, rhs)) = cleaned.split_once('=') {
        let rhs_clean = rhs.trim().trim_matches(|c| matches!(c, '"' | '\'' | '`'));
        if !rhs_clean.is_empty() && is_ignored_path_single(rhs_clean, ignore_patterns) {
            return true;
        }
    }

    false
}

fn is_ignored_path_single(cleaned: &str, ignore_patterns: &[String]) -> bool {
    let normalized_path = cleaned.replace('\\', "/").to_lowercase();
    let basename = normalized_path.rsplit('/').next().unwrap_or("");
    let home = home_dir()
        .to_string_lossy()
        .replace('\\', "/")
        .to_lowercase();

    for raw_pattern in ignore_patterns {
        let mut pat = raw_pattern.trim().replace('\\', "/").to_lowercase();
        if pat.is_empty() {
            continue;
        }
        if let Some(rest) = pat.strip_prefix("~/") {
            pat = format!("{}/{}", home.trim_end_matches('/'), rest);
        }

        if pat.contains('/') {
            let trimmed_pat = pat.trim_end_matches('/');
            if glob_match(&pat, &normalized_path)
                || normalized_path == trimmed_pat
                || normalized_path.starts_with(&format!("{}/", trimmed_pat))
                || (!pat.starts_with('/')
                    && (normalized_path.contains(&format!("/{}/", trimmed_pat))
                        || normalized_path.ends_with(&format!("/{}", trimmed_pat))))
            {
                return true;
            }
        } else if glob_match(&pat, basename) || glob_match(&format!("*/{}", pat), &normalized_path)
        {
            return true;
        }
    }
    false
}

/// Lightweight `*` and `?` wildcard matcher (case-sensitive; callers lowercase both sides).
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

/// Redacts sensitive tokens, passwords, URLs with credentials, and SSH targets from shell commands
/// and tool summaries.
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

fn redact_sensitive_text(input: &str, max_chars: usize) -> Option<String> {
    const SENSITIVE_KEYS: &[&str] = &[
        "token",
        "key",
        "password",
        "passwd",
        "pwd",
        "secret",
        "auth",
        "credential",
        "bearer",
        "cookie",
        "jwt",
        "dsn",
        "private",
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
    ];
    const REDACT_NEXT_FLAGS: &[&str] = &[
        "-p",
        "--password",
        "--passwd",
        "--token",
        "--api-key",
        "--apikey",
        "--secret",
        "--auth",
        "-u",
        "--user",
        "bearer",
        "basic",
        "token",
        "apikey",
        "secret",
        "password",
    ];

    let words: Vec<&str> = input.split_whitespace().collect();
    if words.is_empty() {
        return None;
    }

    let mut out = Vec::with_capacity(words.len());
    let mut redact_next = false;

    for w in words {
        let stripped = w.trim_matches(|c| c == '"' || c == '\'' || c == ',' || c == ';');
        let lower = stripped.to_lowercase();

        if redact_next {
            out.push("[redacted]".to_string());
            redact_next = false;
            continue;
        }

        if REDACT_NEXT_FLAGS.contains(&lower.as_str()) {
            out.push(w.to_string());
            redact_next = true;
            continue;
        }

        // URL containing embedded credentials: https://user:pass@host
        if (lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("postgres://")
            || lower.starts_with("postgresql://")
            || lower.starts_with("mysql://")
            || lower.starts_with("redis://")
            || lower.starts_with("mongodb://")
            || lower.starts_with("mongodb+srv://"))
            && stripped.contains('@')
        {
            out.push("[redacted-url]".to_string());
            continue;
        }

        // Known secret token prefixes
        if SECRET_PREFIXES.iter().any(|p| lower.starts_with(p)) {
            out.push("[redacted]".to_string());
            continue;
        }

        // Key=Value or Key:Value containing a sensitive keyword
        if (w.contains('=') || w.contains(':')) && SENSITIVE_KEYS.iter().any(|k| lower.contains(k))
        {
            out.push("[redacted]".to_string());
            continue;
        }

        // SSH-like user@host target
        if stripped.contains('@')
            && !stripped.starts_with('@')
            && !stripped.ends_with('@')
            && !stripped.contains('/')
        {
            out.push("[host]".to_string());
            continue;
        }

        out.push(w.to_string());
    }

    let joined = out.join(" ");
    Some(truncate_chars(&joined, max_chars))
}

/// Strips details from a `HookEvent` according to privacy policy before sending over IPC.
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

/// Renders a `HookEvent` into Discord Rich Presence strings, enforcing privacy rules.
pub fn render_status(event: &HookEvent, cfg: &Config) -> RenderedStatus {
    let eff = EffectivePrivacy::from_config(&cfg.privacy);
    let lang = cfg.behavior.language;
    let icons = &cfg.discord.small_icons;
    let texts = &cfg.texts;

    // Strict mode or sensitive path -> completely hide what the agent is doing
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
        return RenderedStatus {
            kind: ActivityKind::Stealth,
            state: truncate_chars(&state, 128),
            details: details.map(|d| truncate_chars(&d, 128)),
            small_icon: icons.thinking.clone(),
            small_text: truncate_chars(&state, 128),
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
                if let Some(tool) = &event.tool_name {
                    Some(match lang {
                        Language::Ru => format!("Инструмент: {}", truncate_chars(tool, 30)),
                        Language::En => format!("Tool: {}", truncate_chars(tool, 30)),
                    })
                } else {
                    texts.thinking_details.clone().or_else(|| match lang {
                        Language::Ru => Some("Работает с AI-агентом".to_string()),
                        Language::En => Some("Working with AI agent".to_string()),
                    })
                }
            } else {
                texts.thinking_details.clone().or_else(|| match lang {
                    Language::Ru => Some("Работает с AI-агентом".to_string()),
                    Language::En => Some("Working with AI agent".to_string()),
                })
            };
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
        state: truncate_chars(&state, 128),
        details: details.map(|d| truncate_chars(&d, 128)),
        small_icon: icon,
        small_text: truncate_chars(&small_text, 128),
    }
}
