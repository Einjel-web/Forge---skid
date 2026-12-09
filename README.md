# FORGE

**A free, local-first coding agent that runs on your own computer.**

You give FORGE a task like *"fix this failing test"*. It reads your code, edits files and
runs commands in your workspace, and keeps going until the task is done. Every edit and
command is shown to you, can be paused, and (by default) needs your approval.

The model behind it is your choice, reached only through **official APIs**:

| Provider | Cost | Privacy | Get started |
|---|---|---|---|
| **Google Gemini** (default) | Free tier with a Google account | Free-tier prompts may be used by Google to improve its products | Key from [AI Studio](https://aistudio.google.com/apikey) |
| **OpenRouter** | Models ending in `:free` cost nothing (small daily limits) | Depends on the model's host | Key from [openrouter.ai/keys](https://openrouter.ai/keys) |
| **Ollama** (local) | Free, unlimited | Nothing leaves your computer | Install [Ollama](https://ollama.com), then `ollama pull qwen2.5-coder` |
| **Custom** | Whatever you choose | Whatever you choose | Any OpenAI-compatible URL (LM Studio, a paid API, …) |

Providers form a fallback chain: if the first one is rate-limited or down, FORGE tries the
next one and **tells you** which model answered. Nothing switches silently.

---

## Read this first

- **Your code goes to the provider you choose.** Every file the agent reads is sent to that
  provider as part of the conversation. Use Ollama if code must not leave your machine, and
  check your provider's data policy (free tiers often allow training on your prompts).
- **The agent runs real commands.** Keep the default permission mode, which asks before every
  edit and command. `bypassPermissions` mode runs everything without asking — only use it in
  a throwaway workspace. Its command blocklist is a seatbelt, **not a sandbox**.
- **API keys stay on your computer.** They are stored in `~/.forge/providers.json` (or read
  from `GEMINI_API_KEY` / `OPENROUTER_API_KEY`), never shown back in the UI, and sent only
  to their own provider.

## Install

Download `FORGE-Setup-vX.Y.Z.exe` from the
[releases page](https://github.com/Einjel-web/Forge---skid/releases) and run it.

First run: **Settings → Model providers** → paste a Gemini key (or start Ollama) → **Save** →
**Test** → start a task.

## How it works

```
┌──────────── FORGE desktop app (Tauri) ────────────┐
│  React UI ── http://127.0.0.1:20141 ── runtime    │
└───────────────────────────────────────┬───────────┘
                                        │
             forge-runtime (Rust): turn loop · permission gate · tools
             · sandboxed file writes with checkpoints · session log
                                        │ HTTPS (official APIs only)
                    Gemini → OpenRouter → Ollama → custom
```

1. The runtime sends the conversation and the tool list to the model.
2. The model answers with tool calls (native function calling; a text fallback is used for
   small local models that do not support it).
3. Each call goes through the permission gate, then runs: `Read`, `Write`, `Edit`,
   `MultiEdit`, `Glob`, `Grep`, `LS`, `Bash`, `TodoWrite`, `Task` (subagents), `WebFetch`,
   `NotebookRead`, `NotebookEdit`.
4. Results go back to the model; a reply with no tool call is the final answer.

### Safety model

| Layer | What it does |
|---|---|
| Permission modes | `default` asks for every edit and command · `acceptEdits` auto-allows edits · `plan` is read-only · `bypassPermissions` allows all |
| "Always allow" | For `Bash`, remembers **only that exact command**, never all commands |
| File sandbox | File tools are confined to the workspace (symlink- and `..`-safe). `Bash` is **not** confined — that is why it asks first |
| Checkpoints | Every write is verified and checkpointed; restore from the UI |
| WebFetch | Public http(s) only; localhost, LAN and cloud-metadata addresses are refused; redirects are not followed blindly |
| Local API | Listens on `127.0.0.1` only, rejects foreign `Host` headers (DNS rebinding) and cross-site requests |

## Build from source

Prerequisites: Rust (stable), Node 20+, pnpm 10.

```bash
pnpm install
pnpm -C ui run build                              # UI bundle
cargo test --manifest-path runtime/Cargo.toml     # runtime tests
cargo run --manifest-path runtime/Cargo.toml --bin forge-runtime
# then open http://127.0.0.1:20141/ui/
```

Command-line client (talks to a running runtime):

```bash
forge -p "add a unit test for parse_args"   # run a task
forge --continue                            # resume the last session
forge doctor                                # check workspace, providers, disk
```

Environment variables: `FORGE_WORKSPACE`, `FORGE_DATA_DIR`, `FORGE_PORT`,
`GEMINI_API_KEY`, `OPENROUTER_API_KEY`, `FORGE_LLM_BASE_URL` / `FORGE_LLM_API_KEY` /
`FORGE_LLM_MODEL` (custom provider).

## Repository layout

```
runtime/      Rust: HTTP API, engine (turn loop, providers, permissions), tools, CLI
ui/           React 19 UI (served by the runtime at /ui)
src-tauri/    Tauri 2 desktop shell
ci/           forbidden-strings + committed-key check, bundle-size budget
```

## History

Versions up to 1.0.6 drove a public model-comparison website through browser automation.
That approach broke the site's terms, risked account bans, sent code to a service that may
publish conversations, and broke whenever the site changed. From 2.0 FORGE uses official
APIs only, and CI rejects browser-automation code.

## License

MIT
