# FORGE v1.0.5 — QA round: the bridge was healthy; the health check was broken

**Your v1.0.4 log showed the bridge printing `serving http://127.0.0.1:20140`
— and the runtime calling it dead. The bridge wasn't the failure. The
runtime's HTTP client was. This release fixes the exact defect, locks it
with tests, and adds the gate that would have caught it.**

## Root cause (proven from your log + the code)

```
bridge.log: === forge-bridge: serving http://127.0.0.1:20140 (pid 2912)
guardian:   health check failed: expected value at line 1 column 1
```

1. The bridge's Node adapter **strips `Content-Length`** from responses, so
   Node sends them with **`Transfer-Encoding: chunked`** — every response,
   including `/health`.
2. The runtime's async HTTP client said *"Content-Length responses only"* —
   it read the **raw chunk framing** (`a3\r\n{json}…`) and tried to parse
   that as JSON. A chunk size starting with `a–f` produces **exactly**
   `expected value at line 1 column 1` — your log's message, byte for byte.
3. The guardian therefore declared a **healthy bridge dead**, restarted it
   three times, **killed it**, went red — and red never respawned. Permanent
   bridge-down, caused entirely by the health check.

**Why CI stayed green:** the release gate used PowerShell's
`Invoke-RestMethod`, which decodes chunked natively — so "endpoint answers"
passed while **the runtime's own client could not read it**. Two different
clients, two different verdicts, no gate comparing them. That is the QA gap.

## The fixes

| Layer | Fix |
|---|---|
| Runtime HTTP | `request()` now **decodes chunked responses**; `sse()` streams through a **live chunked decoder** so chat events can never be corrupted by chunk framing either (same latent bug — chat had never been exercised end-to-end in CI) |
| Decoder | Byte-accurate `decode_chunked` (multi-chunk, extensions, UTF-8 boundaries, truncation tolerance) |
| Diagnosis | A non-JSON health body now reports **the first 160 characters of the body** in the pause reason — a failure like this diagnoses itself instantly |
| Self-heal | **Red is no longer a dead end**: every 60s one probe respawn; red clears only when health genuinely passes (visible until then) |
| Tests | 6 new deterministic tests: chunked decode (incl. the exact hex-size case), live chunked `/get`, live chunked **SSE** event framing — run on Linux + Windows CI |
| QA gates | Release now asserts (a) bridge `/health` **is the JSON contract** (`service == forge-bridge`), and (b) **the runtime's own Rust client** reports `bridge.healthy == true` on the installed app — the exact field-failure path, gated |

## On your machine

Install `FORGE-Setup-v1.0.5.exe`. Expected: bridge chip goes `starting → ok`
within a few seconds, the engine's wait passes immediately, your task runs.
If anything fails, the pause reason now contains the guardian status **and**
the relevant body/log — send it verbatim; there is nothing left to infer.

## Note on "local AI does the local jobs"

FORGE already is that split: LMArena plans, this machine executes — every
tool call, edit and approval runs locally, visible and logged. A
fully-local planner (no LMArena) would be a different product mode; it is
not simulated or faked here. The bridge path above is fixed for real.

### SHA-256

See `SHA256SUMS.txt` on this release. PowerShell: `Get-FileHash <file> -Algorithm SHA256`.
