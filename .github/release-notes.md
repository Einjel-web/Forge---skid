# v2.0.0 — official model APIs, no browser automation

## Changed

- **Models are reached only through official APIs.** The browser bridge into a
  third-party chat website is gone: no Chrome window, no selectors, no
  calibration, no account-ban risk. Providers: **Google Gemini** (default, free
  tier), **OpenRouter** (free `:free` models), **Ollama** (local, offline) and
  any **OpenAI-compatible** endpoint. Configure them in Settings → Model providers.
- **Native tool calling.** Models call tools through their function-calling API;
  small local models without it fall back to a text protocol automatically.
- **Visible fallback chain.** If a provider is rate-limited or down, the next one
  is used and the UI says which model answered.

## Security

- The runtime now listens on **127.0.0.1 only** (it previously listened on all
  network interfaces, so anyone on the same network could reach it).
- Requests with a foreign `Host` header (DNS rebinding) or a foreign `Origin`
  (cross-site pages) are refused.
- "Always allow" for `Bash` now covers **that exact command only**.
- `WebFetch` supports https and refuses localhost, private-network and
  cloud-metadata addresses; redirects are reported, not followed blindly.
- The bypass-mode command blocklist was rewritten and is documented honestly as
  a seatbelt, not a sandbox. It now also applies to "always allowed" commands.
- CI fails on browser-automation code and on committed API keys.

## Upgrading from 1.x

Open Settings → Model providers, paste a free Gemini key
(https://aistudio.google.com/apikey) or start Ollama, then Save and Test.
Old sessions still load.
