# v1.0.6 — Chrome on a dedicated FORGE profile + local AI fallback

## Fixed (v1.0.5 field report: `bridge-error: Chrome profile is in use` / "wrong flag issue")

- **The bridge no longer touches your real Chrome profile.** It used to launch
  Chrome with your own `User Data` folder — locked while Chrome runs (the
  180s "profile is in use" failure) and refused by Chrome for remote debugging
  ("DevTools remote debugging requires a non-default data directory" — the
  stability/flag warning Chrome showed). It now uses a dedicated
  `FORGE_DATA_DIR/chrome-profile`; **log into LMArena once** in the FORGE
  window and the login persists there. `FORGE_BRIDGE_PROFILE` still overrides.
- **Channel auto-fallback:** Chrome if installed → Microsoft Edge (ships with
  Windows) → clear error with remediation; `FORGE_BRIDGE_CHANNEL` still overrides.
- **Release gate:** the installer must actually open the browser on the
  dedicated profile (`POST /calibrate` in CI) — profile/flag failures fail the
  release build.

## Added — "the local AI will do the local jobs"

- **Local planner fallback:** when the LMArena bridge is down, the engine turns
  to a real local OpenAI-compatible server instead of pausing:
  - auto-detects a running **Ollama** (127.0.0.1:11434), **LM Studio** (:1234)
    or **llama.cpp** (:8080) — model ids come from the server's own listing;
  - or point at any server: `FORGE_LOCAL_PLANNER_URL` +
    `FORGE_LOCAL_PLANNER_MODEL`;
  - replies use the same 14-tool fence grammar the bridge parses;
  - the Title bar shows an amber **local AI** chip while the fallback is in
    use; `/health` reports `planner`;
  - only when neither bridge nor local server exists does FORGE pause — and
    then it says exactly what to install (auto-resumes when the bridge
    returns).
- Selftests 51 → 58 (profile never defaults to your real Chrome dir, explicit
  override wins, channel matrix).

## Upgrade

Close FORGE and any leftover FORGE automation Chrome window, install v1.0.6,
start a task, log into LMArena once in the window that opens. If you run a
local Ollama/LM Studio/llama.cpp server, it is picked up automatically when
the bridge is unavailable. Files: `FORGE-Setup-v1.0.6.exe` + `SHA256SUMS.txt`.
