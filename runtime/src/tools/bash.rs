//! Bash tool (§6.5): cross-platform process-tree kill, timeout returns
//! partial output + timeout error. Never silent.

use std::path::Path;
use std::time::Duration;

use tokio::process::Command;

pub struct BashOutcome {
    pub stdout: String,
    pub stderr: String,
    pub code: Option<i32>,
    pub timed_out: bool,
}

fn shell_and_args(command: &str) -> (String, Vec<String>) {
    if cfg!(windows) {
        ("cmd".into(), vec!["/C".into(), command.to_string()])
    } else {
        ("/bin/sh".into(), vec!["-c".into(), command.to_string()])
    }
}

/// Kill the whole process tree rooted at `pid` (§6.5).
pub fn kill_tree(pid: u32) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x0800_0000)
            .status();
    }
    #[cfg(unix)]
    {
        // The child was spawned with setsid → negative pid hits the group.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
    }
}

pub async fn run(command: &str, timeout_secs: u64, cwd: &Path) -> BashOutcome {
    let (prog, args) = shell_and_args(command);
    let mut cmd = Command::new(prog);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    // Own process group on unix so kill_tree can hit the whole tree (§6.5).
    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    // Windows: tool output is piped — never flash a console per command.
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return BashOutcome {
                stdout: String::new(),
                stderr: format!("spawn failed: {e}"),
                code: None,
                timed_out: false,
            };
        }
    };
    let pid = child.id();

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let out_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut s) = stdout_pipe.take() {
            use tokio::io::AsyncReadExt;
            let _ = s.read_to_end(&mut buf).await;
        }
        buf
    });
    let err_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr_pipe.take() {
            use tokio::io::AsyncReadExt;
            let _ = s.read_to_end(&mut buf).await;
        }
        buf
    });

    let timeout = Duration::from_secs(timeout_secs.clamp(1, 600));
    let status = tokio::select! {
        res = child.wait() => res.ok(),
        _ = tokio::time::sleep(timeout) => {
            if let Some(p) = pid {
                kill_tree(p);
            }
            let _ = child.wait().await;
            None
        }
    };

    let stdout = out_task.await.unwrap_or_default();
    let stderr = err_task.await.unwrap_or_default();
    let timed_out = status.is_none();
    BashOutcome {
        stdout: String::from_utf8_lossy(&stdout).to_string(),
        stderr: String::from_utf8_lossy(&stderr).to_string(),
        code: status.and_then(|s| s.code()),
        timed_out,
    }
}
