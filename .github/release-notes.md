# FORGE v1.0.4 — the bridge explains itself and recovers by itself

**Your session log told the real story: the runtime and UI work, but the
planner bridge never came up — `connect 127.0.0.1:20140: actively refused` —
and the session just kept flip-flopping paused/running with no reason and no
recovery. v1.0.4 fixes the bridge startup chain end to end.**

## What your log proved (facts, not guesses)

```
msg "cheat engine" → paused: bridge-down (os error 10061) → running → paused: bridge-down
```

1. **The bridge was not listening** when the engine needed it (first launch
   takes a while — the bridge materializes its browser bundle before it can
   answer).
2. **The engine gave up immediately** — no patience for a bridge that
   starts a few seconds late.
3. **Nothing recovered automatically** — even when the bridge would come up
   later, the session stayed paused until someone clicked.
4. **The bridge's own output was discarded** (`Stdio::null()`), and the
   discovery fallback launched `arena-bridge/scripts/serve.ts` — **a file
   that does not exist**. If discovery missed, the bridge died invisibly.

## The fixes

| Defect | Fix |
|---|---|
| Blind instant failure | **The engine waits up to 60s for the bridge** (`wait_for_bridge`) before driving a turn — first-launch materialization is expected, not fatal |
| No recovery | **The guardian auto-resumes sessions paused with `bridge-down`** the moment the bridge answers health again — permission/model/operator pauses are never touched |
| Silent bridge | **All bridge output goes to `data/bridge.log`**, with a timestamped header per spawn attempt; the engine's pause message now carries the guardian's reason **and the log tail** |
| Fictional fallback | Bridge discovery is a **BFS over the whole install tree**; the dev-tree fallback exists only when `arena-bridge/src/cli.ts` really exists — otherwise you get an explicit *"forge-bridge.exe not found — incomplete install"* instead of a phantom `npx` launch |
| Red is invisible | Spawn failures and red transitions now **emit events** the UI already displays; `/health`, Settings and the title-bar chip show the guardian's exact reason |
| CI blind spot | The release gate now boots the **installed runtime with the managed bridge** (no external-bridge shortcut) and requires `http://127.0.0.1:20140/health` to answer — first-run materialization included — or the release fails with the `bridge.log` tail |

## Recovery semantics (what you'll see)

- Session pauses with `bridge-down: … guardian: … bridge.log: …` — a message
  that diagnoses itself.
- When the bridge is healthy, those sessions **resume on their own** and the
  turn continues; the title-bar chip flips `bridge starting → ok`.
- If the bridge is genuinely broken (missing exe, antivirus), the reason is
  stated plainly and the log shows every spawn attempt.

## Upgrade

Download `FORGE-Setup-v1.0.4.exe` (the only file), install, launch.

### SHA-256

See `SHA256SUMS.txt` on this release. PowerShell: `Get-FileHash <file> -Algorithm SHA256`.
