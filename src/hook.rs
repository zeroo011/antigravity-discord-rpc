use crate::config::Config;
use crate::ipc_channel::send_hook_event;
use crate::privacy::{
    is_ignored_path, sanitize_command, sanitize_filename, strip_event_for_privacy, truncate_chars,
    ActivityKind, HookEvent,
};
use serde_json::Value;
use std::io::{IsTerminal, Read};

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

pub fn is_ignored_tool(tool_name: &str) -> bool {
    let lower = tool_name.trim().to_lowercase();
    IGNORED_TOOLS.contains(&lower.as_str())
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

fn extract_path_arg(args: &Value) -> &str {
    for key in [
        "Path",
        "path",
        "TargetFile",
        "AbsolutePath",
        "DirectoryPath",
        "SearchPath",
        "Cwd",
    ] {
        if let Some(s) = args.get(key).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                return s;
            }
        }
    }
    ""
}

fn parse_tool_call(
    tool_name: &str,
    args: &Value,
    model: Option<String>,
    cfg: &Config,
) -> HookEvent {
    let lower = tool_name.to_lowercase();
    let ignore = &cfg.privacy.ignore_paths;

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
        let raw_path = extract_path_arg(args);
        let sensitive = is_ignored_path(raw_path, ignore);
        let filename = if sensitive {
            None
        } else {
            sanitize_filename(raw_path)
        };
        return HookEvent {
            kind: ActivityKind::Editing,
            filename,
            command_summary: None,
            tool_name: Some(tool_name.to_string()),
            subagent_role: None,
            model,
            sensitive_context: sensitive,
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
        let raw_path = extract_path_arg(args);
        let sensitive = is_ignored_path(raw_path, ignore);
        let filename = if sensitive {
            None
        } else {
            sanitize_filename(raw_path)
        };
        return HookEvent {
            kind: ActivityKind::Reading,
            filename,
            command_summary: None,
            tool_name: Some(tool_name.to_string()),
            subagent_role: None,
            model,
            sensitive_context: sensitive,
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

        // Check if command or summary touches any ignored path pattern (including quoted tokens & flag=path)
        let sensitive = cmd
            .split_whitespace()
            .any(|tok| is_ignored_path(tok, ignore))
            || is_ignored_path(summary, ignore)
            || summary
                .split_whitespace()
                .any(|tok| is_ignored_path(tok, ignore));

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
            sensitive_context: false,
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
            sensitive_context: false,
        };
    }

    // 6. Subagents / Workflows / Swarm
    if matches!(
        lower.as_str(),
        "invoke_subagent" | "run_workflow" | "swarm" | "define_subagent"
    ) {
        let role = args
            .get("Role")
            .or_else(|| args.get("TypeName"))
            .and_then(Value::as_str)
            .map(|r| truncate_chars(r.trim(), 36))
            .filter(|r| !r.is_empty());

        // If the subagent is specifically the browser agent, categorize as Browser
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
            sensitive_context: false,
        };
    }

    // 7. Generic fallback (MCP tools, custom tools, etc.)
    HookEvent {
        kind: ActivityKind::Thinking,
        filename: None,
        command_summary: None,
        tool_name: Some(truncate_chars(tool_name, 30)),
        subagent_role: None,
        model,
        sensitive_context: false,
    }
}

/// Executes the fast hook command: reads stdin JSON, sends event to daemon, writes hook response.
pub fn run_hook(event_type: &str) {
    const MAX_HOOK_STDIN_BYTES: u64 = 4 * 1024 * 1024;
    let mut raw_input = Value::Null;

    if !std::io::stdin().is_terminal() {
        let mut buf = String::new();
        if std::io::stdin()
            .take(MAX_HOOK_STDIN_BYTES)
            .read_to_string(&mut buf)
            .is_ok()
        {
            let trimmed = buf.trim();
            if !trimmed.is_empty() {
                if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                    raw_input = parsed;
                }
            }
        }
    }

    let cfg = Config::load();
    if let Some(event) = parse_hook_payload(event_type, &raw_input, &cfg) {
        let _ = send_hook_event(event, cfg.behavior.ipc_port);
    }

    if event_type == "PreToolUse" {
        println!(r#"{{"decision":"allow"}}"#);
    } else {
        println!("{{}}");
    }
}
