## FORGE — arena-bridge CLI (Windows x64)

Single-file executable of the FORGE arena-bridge at **milestone M0**. Built by CI
from the tagged source; SHA-256 in `SHA256SUMS.txt`.

### What it does

| command | effect |
|---|---|
| `forge-bridge verify [--fill]` | The M0 gate: launches your installed Google Chrome with your real profile, proves the LMArena login survives a fresh open, checks every DOM selector against the live page, forces chat mode 5× (battle guard), measures the input limit client-side — **zero messages sent** — records Agent Mode evidence, maintains the fingerprint baseline. |
| `forge-bridge inspect [--fill]` | Candidate selector table for every `SEL.*` field, read from the live page; `--fill` writes high-confidence, exactly-one matches into `src/selectors.ts` of a source checkout. |
| `forge-bridge selftest` | Pure-logic tests — no browser, no network. |

### Requirements

- Windows 10/11 x64
- Google Chrome installed (the bridge drives your real Chrome, `channel:'chrome'`)
- An LMArena account you can log into
- Close your own Chrome before `verify` — a browser profile cannot be open in two browsers at once

### Risk disclosure (same as the README)

LMArena is a third-party service. Automating it may violate its terms of service
and can get your account terminated. Files you open in a workspace are sent as
text to the model — they leave your machine. FORGE contains **no detection
evasion of any kind**: no stealth, no webdriver-flag overrides, no fingerprint
mutation, no CAPTCHA solving. LMArena UI changes, outages, and account risk are
outside FORGE's control — when they happen, FORGE pauses with an observable
reason and a resume path; it never corrupts state and never falls back to
another provider.

### Scope, honestly

This release is the **M0 bridge tooling only**: browser lifecycle, selector
fill loop, fingerprinting, diagnostics, and the verify gate. There is no desktop
GUI, no engine runtime, and no chat server yet — those ship with later
milestones, each gated on the previous one. Source for this exact build is the
tag attached to this release.

### Troubleshooting (v0.1.1)

**v0.1.1 fixes the most common one:** double-clicking the exe used to print the
help text into a console window that closed immediately — it looked like a
crash. The window now stays open (press Enter to close), and any fatal error
prints `forge-bridge crashed (…): …` with the stack instead of vanishing.
Scripted runs (pipes, CI) are unaffected. `FORGE_NO_PAUSE=1` disables the wait.

If it still fails on your machine, run it **from a terminal** so the output
persists, and check these:

| symptom | cause | fix |
|---|---|---|
| "Windows protected your PC" dialog | the binary is unsigned (SmartScreen reputation) | More info → Run anyway. The source is the tag on this release; rebuild with the workflow if you prefer. |
| `vcruntime140.dll` / `0xc0000135` / "unable to start correctly" | missing Visual C++ x64 runtime | install the "Microsoft Visual C++ 2015–2022 Redistributable (x64)" |
| antivirus quarantines the file | unsigned single-file executables trip heuristic scanners | restore/allowlist it; the exe makes no network calls except `verify`/`inspect` against lmarena.ai |
| help prints but `selftest` fails | corrupted download | re-download; compare `SHA256SUMS.txt` with `certutil -hashfile <file> SHA256` |
| anything else | — | run `.\forge-bridge-win64-v0.1.1.exe selftest` in a terminal and keep the exact output |

### Verify your download

```
certutil -hashfile forge-bridge-win64-v0.1.1.exe SHA256
```

Compare against `SHA256SUMS.txt`.
