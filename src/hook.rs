use crate::config::Config;
use crate::ipc_channel::send_hook_event;
use crate::privacy::{
    command_touches_ignored_path, is_ignored_path, redact_sensitive_text, sanitize_command,
    sanitize_filename, strip_event_for_privacy, truncate_chars, ActivityKind, HookEvent,
};
use serde::Deserialize;
use serde_json::Value;
use std::io::{BufReader, IsTerminal};

/// Internal UI/bookkeeping tools that should not overwrite meaningful Discord status.
const IGNORED_TOOLS: &[&str] = &[
    "update_focus",
    "update_steps",
    "manage_task",
    "send_message",
    "ask_question",
    "list_plugin_accounts",
    "manage_subagents",
    "schedule",
    "list_resources",
    "todo_write",
];

const PATH_ARG_KEYS: &[&str] = &[
    "Path",
    "path",
    "TargetFile",
    "AbsolutePath",
    "DirectoryPath",
    "SearchPath",
    "SearchDirectory",
    "File",
    "file",
    "file_path",
    "filePath",
    "Uri",
    "uri",
    "Cwd",
    "cwd",
];

pub fn is_ignored_tool(tool_name: &str) -> bool {
    let lower = tool_name.trim().to_lowercase();
    IGNORED_TOOLS.contains(&lower.as_str())
}

/// Lightweight streaming input struct: captures only the small metadata fields we need and
/// lets serde skip giant fields (such as multi-megabyte `Content` / `CodeContent`) in O(1) memory.
#[derive(Debug, Default, Deserialize)]
struct StreamHookInput {
    #[serde(rename = "modelName")]
    model_name: Option<String>,
    model: Option<String>,
    #[serde(rename = "toolCall")]
    tool_call: Option<StreamToolCall>,
    #[serde(rename = "toolName")]
    tool_name: Option<String>,
    #[serde(rename = "toolArgs")]
    tool_args: Option<StreamToolArgs>,
}

#[derive(Debug, Default, Deserialize)]
struct StreamToolCall {
    name: Option<String>,
    args: Option<StreamToolArgs>,
}

#[derive(Debug, Default, Deserialize)]
struct StreamToolArgs {
    #[serde(rename = "Path")]
    path_pascal: Option<String>,
    path: Option<String>,
    #[serde(rename = "TargetFile")]
    target_file: Option<String>,
    #[serde(rename = "AbsolutePath")]
    absolute_path: Option<String>,
    #[serde(rename = "DirectoryPath")]
    directory_path: Option<String>,
    #[serde(rename = "SearchPath")]
    search_path: Option<String>,
    #[serde(rename = "SearchDirectory")]
    search_directory: Option<String>,
    #[serde(rename = "File")]
    file_pascal: Option<String>,
    file: Option<String>,
    file_path: Option<String>,
    #[serde(rename = "filePath")]
    file_path_camel: Option<String>,
    #[serde(rename = "Uri")]
    uri_pascal: Option<String>,
    uri: Option<String>,
    #[serde(rename = "Cwd")]
    cwd_pascal: Option<String>,
    cwd: Option<String>,
    #[serde(rename = "CommandLine")]
    command_line: Option<String>,
    command: Option<String>,
    #[serde(rename = "toolSummary")]
    tool_summary: Option<String>,
    #[serde(rename = "ServerName")]
    server_name: Option<String>,
    #[serde(rename = "Role")]
    role: Option<String>,
    #[serde(rename = "TypeName")]
    type_name: Option<String>,
}

impl StreamToolArgs {
    fn to_json_value(&self) -> Value {
        let mut map = serde_json::Map::new();
        let pairs: &[(&str, &Option<String>)] = &[
            ("Path", &self.path_pascal),
            ("path", &self.path),
            ("TargetFile", &self.target_file),
            ("AbsolutePath", &self.absolute_path),
            ("DirectoryPath", &self.directory_path),
            ("SearchPath", &self.search_path),
            ("SearchDirectory", &self.search_directory),
            ("File", &self.file_pascal),
            ("file", &self.file),
            ("file_path", &self.file_path),
            ("filePath", &self.file_path_camel),
            ("Uri", &self.uri_pascal),
            ("uri", &self.uri),
            ("Cwd", &self.cwd_pascal),
            ("cwd", &self.cwd),
            ("CommandLine", &self.command_line),
            ("command", &self.command),
            ("toolSummary", &self.tool_summary),
            ("ServerName", &self.server_name),
            ("Role", &self.role),
            ("TypeName", &self.type_name),
        ];
        for (k, v) in pairs {
            if let Some(s) = v {
                map.insert((*k).to_string(), Value::String(s.clone()));
            }
        }
        Value::Object(map)
    }
}

impl StreamHookInput {
    fn to_json_value(&self) -> Value {
        let mut root = serde_json::Map::new();
        if let Some(m) = &self.model_name {
            root.insert("modelName".to_string(), Value::String(m.clone()));
        }
        if let Some(m) = &self.model {
            root.insert("model".to_string(), Value::String(m.clone()));
        }
        if let Some(tc) = &self.tool_call {
            let mut tc_map = serde_json::Map::new();
            if let Some(n) = &tc.name {
                tc_map.insert("name".to_string(), Value::String(n.clone()));
            }
            if let Some(a) = &tc.args {
                tc_map.insert("args".to_string(), a.to_json_value());
            }
            root.insert("toolCall".to_string(), Value::Object(tc_map));
        }
        if let Some(n) = &self.tool_name {
            root.insert("toolName".to_string(), Value::String(n.clone()));
        }
        if let Some(a) = &self.tool_args {
            root.insert("toolArgs".to_string(), a.to_json_value());
        }
        Value::Object(root)
    }
}

/// Parses an Antigravity hook event JSON payload into a normalized `HookEvent`.
/// Returns `None` if the event should be ignored (e.g. noisy internal UI tool).
pub fn parse_hook_payload(event_type: &str, raw: &Value, cfg: &Config) -> Option<HookEvent> {
    let model = raw
        .get("modelName")
        .or_else(|| raw.get("model"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let event = match event_type {
        "PreInvocation" => HookEvent {
            kind: ActivityKind::Thinking,
            filename: None,
            command_summary: None,
            tool_name: None,
            subagent_role: None,
            model,
            sensitive_context: false,
        },
        "PreToolUse" => {
            let tool_call = raw.get("toolCall").unwrap_or(&Value::Null);
            let tool_name = tool_call
                .get("name")
                .or_else(|| raw.get("toolName"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();

            if tool_name.is_empty() || is_ignored_tool(tool_name) {
                return None;
            }

            let args = tool_call
                .get("args")
                .or_else(|| raw.get("toolArgs"))
                .unwrap_or(&Value::Null);

            parse_tool_call(tool_name, args, model, cfg)
        }
        "Stop" | "SessionStart" => HookEvent {
            kind: ActivityKind::Idle,
            filename: None,
            command_summary: None,
            tool_name: None,
            subagent_role: None,
            model,
            sensitive_context: false,
        },
        _ => return None,
    };

    Some(strip_event_for_privacy(event, &cfg.privacy))
}

/// Collects all present path/cwd argument values so every single one is checked against `ignore_paths`.
fn collect_path_args(args: &Value) -> Vec<&str> {
    let mut paths = Vec::new();
    for key in PATH_ARG_KEYS {
        if let Some(s) = args.get(key).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                paths.push(s);
            }
        }
    }
    paths
}

fn any_path_ignored(paths: &[&str], ignore: &[String]) -> bool {
    paths.iter().any(|p| is_ignored_path(p, ignore))
}

fn primary_filename(paths: &[&str]) -> Option<String> {
    paths.iter().find_map(|p| sanitize_filename(p))
}

fn parse_tool_call(
    tool_name: &str,
    args: &Value,
    model: Option<String>,
    cfg: &Config,
) -> HookEvent {
    let lower = tool_name.to_lowercase();
    let ignore = &cfg.privacy.ignore_paths;
    let all_paths = collect_path_args(args);
    let paths_sensitive = any_path_ignored(&all_paths, ignore);

    // 1. File editing / creation / deletion
    if matches!(
        lower.as_str(),
        "edit_file"
            | "write_file"
            | "write_to_file"
            | "replace_file_content"
            | "multi_replace_file_content"
            | "delete_file"
    ) {
        let filename = if paths_sensitive {
            None
        } else {
            primary_filename(&all_paths)
        };
        return HookEvent {
            kind: ActivityKind::Editing,
            filename,
            command_summary: None,
            tool_name: Some(tool_name.to_string()),
            subagent_role: None,
            model,
            sensitive_context: paths_sensitive,
        };
    }

    // 2. Reading / exploring codebase
    if matches!(
        lower.as_str(),
        "read_file"
            | "view_file"
            | "view_file_outline"
            | "view_code_item"
            | "find_by_name"
            | "grep_search"
            | "list_dir"
            | "read_resource"
    ) {
        let filename = if paths_sensitive {
            None
        } else {
            primary_filename(&all_paths)
        };
        return HookEvent {
            kind: ActivityKind::Reading,
            filename,
            command_summary: None,
            tool_name: Some(tool_name.to_string()),
            subagent_role: None,
            model,
            sensitive_context: paths_sensitive,
        };
    }

    // 3. Terminal / shell commands
    if matches!(
        lower.as_str(),
        "run_command" | "command_status" | "send_command_input"
    ) {
        let cmd = args
            .get("CommandLine")
            .or_else(|| args.get("command"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let summary = args
            .get("toolSummary")
            .and_then(Value::as_str)
            .unwrap_or("");

        // Check Cwd/path args, command line tokens (quote-aware), AND summary tokens
        let sensitive = paths_sensitive
            || command_touches_ignored_path(cmd, ignore)
            || command_touches_ignored_path(summary, ignore);

        let command_summary = if sensitive {
            None
        } else {
            sanitize_command(cmd, summary)
        };
        return HookEvent {
            kind: ActivityKind::Terminal,
            filename: None,
            command_summary,
            tool_name: Some(tool_name.to_string()),
            subagent_role: None,
            model,
            sensitive_context: sensitive,
        };
    }

    // 4. Browser / DevTools automation
    if lower.contains("chrome-devtools")
        || lower.contains("browser")
        || (lower == "call_mcp_tool"
            && args
                .get("ServerName")
                .and_then(Value::as_str)
                .map(|s| s.to_lowercase().contains("chrome-devtools"))
                .unwrap_or(false))
    {
        return HookEvent {
            kind: ActivityKind::Browser,
            filename: None,
            command_summary: None,
            tool_name: Some(tool_name.to_string()),
            subagent_role: None,
            model,
            sensitive_context: paths_sensitive,
        };
    }

    // 5. Web / docs research
    if matches!(
        lower.as_str(),
        "search_web" | "web_search" | "read_url_content" | "search_marketplace"
    ) || lower.contains("search_docs")
        || lower.contains("get_doc")
        || lower.contains("context7")
    {
        return HookEvent {
            kind: ActivityKind::Research,
            filename: None,
            command_summary: None,
            tool_name: Some(tool_name.to_string()),
            subagent_role: None,
            model,
            sensitive_context: paths_sensitive,
        };
    }

    // 6. Subagents / Workflows / Swarm
    if matches!(
        lower.as_str(),
        "invoke_subagent" | "run_workflow" | "swarm" | "define_subagent"
    ) {
        let raw_role = args
            .get("Role")
            .or_else(|| args.get("TypeName"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|r| !r.is_empty());

        let role_sensitive = raw_role
            .map(|r| command_touches_ignored_path(r, ignore))
            .unwrap_or(false);
        let sensitive = paths_sensitive || role_sensitive;

        let role = if sensitive {
            None
        } else {
            raw_role.and_then(|r| redact_sensitive_text(r, 36))
        };

        let is_browser_subagent = args
            .get("TypeName")
            .and_then(Value::as_str)
            .map(|t| t.eq_ignore_ascii_case("browser"))
            .unwrap_or(false);

        return HookEvent {
            kind: if is_browser_subagent {
                ActivityKind::Browser
            } else {
                ActivityKind::Subagent
            },
            filename: None,
            command_summary: None,
            tool_name: Some(tool_name.to_string()),
            subagent_role: role,
            model,
            sensitive_context: sensitive,
        };
    }

    // 7. Generic fallback (MCP tools, custom tools, etc.) — still checks all path/cwd args
    HookEvent {
        kind: ActivityKind::Thinking,
        filename: None,
        command_summary: None,
        tool_name: if paths_sensitive {
            None
        } else {
            Some(truncate_chars(tool_name, 30))
        },
        subagent_role: None,
        model,
        sensitive_context: paths_sensitive,
    }
}

/// Executes the fast hook command: streams stdin JSON (ignoring giant content fields),
/// sends privacy-stripped event to daemon, and writes Antigravity hook response.
pub fn run_hook(event_type: &str) {
    let mut raw_input = Value::Null;

    if !std::io::stdin().is_terminal() {
        let reader = BufReader::new(std::io::stdin().lock());
        if let Ok(parsed) = serde_json::from_reader::<_, StreamHookInput>(reader) {
            raw_input = parsed.to_json_value();
        }
    }

    let cfg = Config::load_for_hook();
    if let Some(event) = parse_hook_payload(event_type, &raw_input, &cfg) {
        let _ = send_hook_event(event, cfg.behavior.ipc_port);
    }

    if event_type == "PreToolUse" {
        println!(r#"{{"decision":"allow"}}"#);
    } else {
        println!("{{}}");
    }
}
