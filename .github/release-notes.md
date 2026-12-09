# FORGE v1.0.3 — startup that explains itself (and actually starts)

**v1.0.2 fixed the black window; the runtime still failed to come up on a real
machine while passing CI. v1.0.3 closes that gap with a startup path that is
faster, self-diagnosing, and gated on the user's real boot sequence.**

## What was wrong (honest critique)

1. **The diagnostic page didn't diagnose.** It showed the *path* of
   `runtime.log` but never its *content* — even though the exact reason
   (bind failure, panic, antivirus kill) was already written there. Users
   should never have to open a file to learn why.
2. **The health gate was blind to a dead child.** A runtime that exited in
   100 ms produced the same "timed out after 12s" as one still starting —
   the real error stayed hidden and the app waited the full timeout anyway.
3. **The runtime burned 3 seconds before opening its port** fetching a
   repair prompt that can never succeed at boot (the bridge is spawned by
   the runtime itself, milliseconds later). Pure startup tax.
4. **CI never tested the user's boot path.** Release gates set
   `FORGE_BRIDGE_EXTERNAL=1`, so the managed-bridge startup — what every
   user actually runs — was untested.
5. **No preflight for the port.** A stale FORGE runtime from an earlier
   launch, another program, or a Windows reserved/excluded port range
   would kill the new runtime *after* spawn with nothing visible.

## What v1.0.3 does

- **Bind-first runtime**: `/health` answers in well under a second. The
  repair prompt is now refreshed in the background once the bridge answers
  (and the ring log records it) — startup never waits on it.
- **Liveness-aware health gate**: if the runtime process exits, the app
  fails *immediately* with "exited (exit code N)" instead of waiting out
  the timeout. Timeout raised to 20s (only reached when the process is
  alive but stuck) — with an explicit antivirus hint when the log is empty.
- **The error page now prints the last lines of `runtime.log`** plus
  actionable checks (antivirus, port held/reserved, reinstall). Same tail
  appears live in Settings → Runtime and via `runtime_status`.
- **Visible progress**: after ~1s of waiting the window shows a
  "FORGE is starting" page — never a blank window during startup.
- **Port preflight**: before spawning, the app grabs `127.0.0.1:20141`
  itself; if that fails you get an immediate, specific error naming the
  real cause (stale runtime / other program / Windows reserved range).
- **Live status truth**: the title-bar chip and Settings now verify the
  child is alive *and* the port still answers on every poll — no stale
  "healthy" after the runtime dies.
- **CI tests the real path**: the install gate no longer sets
  `FORGE_BRIDGE_EXTERNAL` — the installed runtime must answer `/health`
  while spawning and supervising the managed bridge, exactly as on a user
  machine, before the release ships.

## If it still fails

It won't be silent: the window shows the reason **and the log output**.
Send the text on that screen (it includes the log tail) — no file digging
required.

## Upgrade

Download `FORGE-Setup-v1.0.3.exe` (the only file), install, launch.

### SHA-256

See `SHA256SUMS.txt` on this release. PowerShell: `Get-FileHash <file> -Algorithm SHA256`.
