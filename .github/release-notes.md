# FORGE v1.0.1 — launch reliability & one-artifact release

**The v1.0.0 window showed a dead connection (`ERR_CONNECTION_REFUSED`) with no explanation. v1.0.1 fixes the launch path so the app either comes up healthy or tells you exactly why, in the window itself.**

## What went wrong in v1.0.0

- The window navigated to `127.0.0.1:20141` immediately — before the runtime was ready — so the embedded browser showed a hard connection-refused page that could never recover.
- Spawn/crash errors were written to hidden stderr: zero feedback, ever.
- A console subprocess appeared with no output (useless, confusing).
- Nothing guaranteed the runtime binaries were actually present next to the installed app.

## What v1.0.1 does

- **Health-gated startup**: the app spawns the runtime, waits (up to 12s) for a real `/health` answer, and only then loads the UI. No more racing the runtime.
- **Visible failure, in the window**: if the runtime can't start, you get a diagnostic page with the exact reason, the data-directory path, and `runtime.log`'s location — plus the same detail in Settings → Runtime.
- **`runtime.log`**: every spawn attempt, exit code, and error is written to `runtime.log` in the FORGE data folder (title bar → Settings → *Open logs folder*).
- **Live status chips**: the title bar now shows `runtime ok · pid N` / `runtime starting…` / `runtime <error>` next to the bridge chip — nothing is silent.
- **No stray consoles**: every child process (runtime, bridge, tool commands, taskkill) is spawned with `CREATE_NO_WINDOW`.
- **Self-contained binaries**: release builds use the static CRT — a missing Visual C++ redistributable can no longer silently kill the runtime.
- **One artifact**: the release contains exactly one installer — `FORGE-Setup-<version>.exe` (runtime + bridge + UI inside) plus `SHA256SUMS.txt`. No more portable-zip/standalone-exe confusion.

## If it still fails to start

The window itself will show the reason and the log path. Send:

1. The text from the diagnostic page, and
2. `%LOCALAPPDATA%\.forge\runtime.log`

## Upgrade

Uninstall v1.0.0 (optional) → run `FORGE-Setup-v1.0.1.exe` → launch from the Start menu / desktop shortcut.

### SHA-256

Checksums ship in `SHA256SUMS.txt` on this release. Verify with `Get-FileHash <file> -Algorithm SHA256` (PowerShell) or `sha256sum` (Git Bash).
