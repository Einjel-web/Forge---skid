//! `forge` — thin client of the runtime (§3/cli).
//!
//!   forge doctor [--live]
//!   forge -p <task> [--output-format stream-json] [--append-system-prompt <s>] [--add-dir <d>]
//!   forge --continue | --resume <id>
//!   forge cost
//!
//! Talks HTTP to 127.0.0.1:20141 only. Reports token counts and throttle
//! headroom — never currency (§0.3).

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let runtime = std::env::var("FORGE_PORT").unwrap_or_else(|_| "20141".into());
    let base = format!("http://127.0.0.1:{runtime}");

    match args.first().map(String::as_str) {
        Some("doctor") => match forge_runtime::http::blocking_get(&base, "/doctor") {
            Ok(body) => {
                println!("{body}");
                let failed = body.contains("\"status\":\"fail\"");
                if failed {
                    return ExitCode::from(1);
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("forge: runtime not reachable at {base}: {e}");
                ExitCode::from(1)
            }
        },
        Some("cost") => match forge_runtime::http::blocking_get(&base, "/cost") {
            Ok(body) => {
                println!("{body}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("forge: runtime not reachable at {base}: {e}");
                ExitCode::from(1)
            }
        },
        Some("-p") => {
            let task = args[1..].iter().take_while(|a| *a != "--output-format").cloned().collect::<Vec<_>>().join(" ");
            if task.trim().is_empty() {
                eprintln!("forge: -p requires a task");
                return ExitCode::from(2);
            }
            forge_runtime::client::run_task(&base, &task, &args)
        }
        Some("--continue") | Some("--resume") => {
            let id = if args[0] == "--resume" {
                args.get(1).cloned()
            } else {
                None
            };
            forge_runtime::client::resume(&base, id.as_deref())
        }
        _ => {
            eprintln!(
                "forge — FORGE CLI\n\nusage:\n  forge doctor [--live]\n  forge -p <task> [--output-format stream-json]\n  forge --continue | --resume <id>\n  forge cost\n"
            );
            ExitCode::from(2)
        }
    }
}
