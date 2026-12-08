# FORGE v1.0.0 — the full desktop app

LMArena decides, FORGE writes. This release is the complete build: planner
bridge, local runtime engine, and the desktop shell — assembled end to end by
CI with every gate green.

## What's in the box

| Artifact | What it is |
| --- | --- |
| `FORGE-Setup-v1.0.0.exe` | NSIS installer (per-user) — installs the desktop app |
| `FORGE-portable-v1.0.0.zip` | Portable folder: `forge.exe`, `forge-runtime.exe`, `forge-bridge.exe`, `ui/`, README |
| `forge-bridge-win64-v1.0.0.exe` | Standalone bridge only (for terminal workflows) |
| `SHA256SUMS.txt` | Hashes for every artifact |

## What it does

- **Planner** — `forge-bridge.exe` drives your own LMArena chat session with
  Playwright. One grammar, one queue, one throttle; replies are parsed
  strictly (`tool` fence or `DONE:`), with a repair budget before pausing.
- **Runtime** — `forge-runtime.exe` is the local server on
  `127.0.0.1:20141`: the turn loop, 14 tools, permission gate (four modes +
  a never-bypassed catastrophic blocklist), transactional file edits
  (match-once → checkpoint → atomic write → SHA-256 verify), session logs,
  diagnostics ring, `doctor`.
- **Desktop app** — `forge.exe` (Tauri) opens the interface at
  `http://127.0.0.1:20141/ui`: transcript with live streaming, permission
  modal with diffs, command palette (Ctrl+K), Esc to pause, settings with
  **Calibrate** (fills selectors from your live DOM — no messages sent) and
  Diagnostics.
- **Browser mode** — the same UI runs from any browser at
  `http://127.0.0.1:20141/ui` without installing anything.

## First run

1. Install Chrome and log into LMArena once in the FORGE Chrome window.
2. Start `forge.exe` (or run `forge-runtime.exe` and open `/ui`).
3. Settings → **Calibrate selectors** — reads your live page, saves them.
4. New task → approve the first edit when the modal appears.

## Honest limitations

- Live LMArena verification runs on your machine (this build cannot be
  exercised against the site from CI); `forge doctor` and the diagnostics
  ring show every failure.
- WebFetch is HTTP-only in this build; WebSearch reports "no backend"
  explicitly rather than pretending.
- Agent Mode is refused with an exact error until a live probe proves the
  affordance exists.
- No stealth, no webdriver masking, no CAPTCHA solving — automation may be
  against LMArena's terms; your account, your call. See the README risk
  note.

## Verify your download

```text
certutil -hashfile FORGE-Setup-v1.0.0.exe SHA256
```

Compare with `SHA256SUMS.txt` from this release.
