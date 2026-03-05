# Qualex + Telegram Integration — Change Summary

This document summarizes the changes added to ZeroClaw for the **Telegram → Qualex-only** flow: every Telegram message is answered by Qualex (login + completions API), with no ZeroClaw LLM or other tools for that channel.

---

## 1. Overview

- **Flow:** User sends a message in Telegram → ZeroClaw receives it → ZeroClaw logs in to Qualex (POST /login, get JWT) → ZeroClaw calls Qualex completions (POST /completions with user message) → Qualex reply is sent back to the user in Telegram.
- **Scope:** When `[qualex] enabled = true`, every Telegram message uses this path only (no agent loop, no PDF/screenshot/etc.).
- **CLI:** Unchanged; CLI still uses the full agent with all tools. Qualex is used for Telegram only (when channels are running).

---

## 2. Config

### 2.1 New config section: `[qualex]`

**File:** `src/config/schema.rs`

- **`QualexConfig`** struct with:
  - `enabled` (bool) — enable Qualex tool and Telegram qualex-only path.
  - `base_url` (Option&lt;String&gt;) — Qualex backend URL (e.g. `http://localhost:3341`).
  - `username` (Option&lt;String&gt;) — Qualex login username (same as Qualex profile).
  - `password` (Option&lt;String&gt;) — Qualex login password.
  - `timeout_secs` (u64) — timeout for login and completions (default 60).
  - `auto_start` (bool) — when true, ZeroClaw starts the Qualex backend process at channel startup (optional).
  - `start_command` (Option&lt;String&gt;) — command to run for Qualex (e.g. `npm run start`); used when `auto_start = true`.
  - `working_dir` (Option&lt;String&gt;) — working directory for `start_command` (optional).

- **`Config`** has a new field: `qualex: QualexConfig`.
- Defaults and schema defaults updated so all config construction sites set `qualex: QualexConfig::default()`.

**File:** `src/config/mod.rs`  
- Re-export of `QualexConfig` added.

---

## 3. Qualex tool

**File:** `src/tools/qualex_completion.rs` (new)

- **`QualexCompletionTool`** implements `Tool`:
  - **Name:** `qualex_completion`.
  - **Parameters:** `prompt` (required), `system_prompt` (optional).
  - **Execute:**  
    1. POST `{base_url}/login` with username/password from config → get `token` (JWT).  
    2. POST `{base_url}/completions` with `Authorization: Bearer <token>`, body `{ "prompt", "stream": false, "include_sources": false }`.  
    3. Return `choices[0].message.content` (or equivalent) as the tool output.
- Uses `QualexConfig` for base_url, credentials, and timeout.
- Unit tests: name/schema, empty/missing prompt returns error, missing config (e.g. no base_url) yields config/connection error.

**File:** `src/tools/mod.rs`

- `pub mod qualex_completion`; `pub use qualex_completion::QualexCompletionTool`.
- In **`all_tools_with_runtime`:** if `root_config.qualex.enabled` then push `QualexCompletionTool::new(root_config.qualex.clone())`.
- Test: `all_tools_includes_qualex_completion_when_qualex_enabled`.

---

## 4. Telegram → Qualex-only path (channel server)

**File:** `src/channels/mod.rs`

- **`ChannelRuntimeContext`** — new field:  
  **`qualex_telegram_only: bool`**  
  Set from `config.qualex.enabled` when the context is built.

- **`run_qualex_telegram_only(ctx, msg)`** (new helper):  
  Finds the `qualex_completion` tool in the registry, runs it with `{"prompt": msg.content}`, returns `Option<String>` (reply text or error message).

- **`process_channel_message`:**  
  Right after `handle_runtime_command_if_needed`, if `msg.channel == "telegram"` and `ctx.qualex_telegram_only`:
  - Call `run_qualex_telegram_only`.
  - On success: append user and assistant turns to conversation history, send the Qualex reply to the Telegram channel, return (no LLM/tool loop).
  - On failure: send a short error message to the user and return.

- All **`ChannelRuntimeContext`** construction sites (production and tests) updated to include `qualex_telegram_only` (production: `config.qualex.enabled`; tests: `false`).

---

## 5. Qualex backend auto-start (optional)

**File:** `src/channels/mod.rs`

- **`maybe_spawn_qualex_backend(qualex: &QualexConfig)`:**  
  If `qualex.enabled && qualex.auto_start` and `qualex.start_command` is non-empty, spawns the command (Windows: `cmd /c <command>`, Unix: `sh -c <command>`), optionally with `working_dir`. Prints "Qualex backend started". Does not wait for the backend to be ready.

- **`start_channels(config)`:**  
  At the beginning, if `config.qualex.enabled && config.qualex.auto_start`, calls `maybe_spawn_qualex_backend(&config.qualex)`. On failure, logs a warning and continues (channels still start).

---

## 6. Onboarding wizard

**File:** `src/onboard/wizard.rs`

- **Imports:** `QualexConfig`, `Password` (dialoguer).
- **`setup_qualex_optional(channels_config: &ChannelsConfig) -> Result<QualexConfig>`:**  
  If Telegram is not configured, returns default (disabled). Otherwise prompts:
  - "Use Qualex for Telegram replies?" (Y/n).
  - If yes: fixed URL `http://localhost:3341` (no URL prompt), then Qualex **username** and **password** (masked). Writes `enabled = true`, `base_url`, `username`, `password`, `timeout_secs = 30`, `auto_start = false`, `start_command = None`, `working_dir = None` into the returned config.
- **Main wizard:** After `setup_channels()`, calls `setup_qualex_optional(&channels_config)` and uses the result as `config.qualex`.
- **Channels repair wizard:** After updating channels config, sets `config.qualex = setup_qualex_optional(&config.channels_config)` and saves.

---

## 7. Other files touched

- **`src/config/schema.rs`** — Unused import `tempfile::TempDir` removed in tests; test uses `tempfile::TempDir::new()` with full path.
- **User config:** `~/.zeroclaw/config.toml` — example `[qualex]` section updated with `timeout_secs`, `auto_start = false`, and commented `start_command` / `working_dir` (user’s file was updated separately).

---

## 8. How to use

1. **Qualex backend:** Run your Qualex app (e.g. on `http://localhost:3341`). Optionally set `[qualex] auto_start = true` and `start_command` (and `working_dir`) so ZeroClaw starts it when starting channels.
2. **Config:** Set `[qualex] enabled = true`, `base_url`, `username`, `password` (same as Qualex profile). Either via onboarding wizard or by editing `config.toml`.
3. **Telegram:** Configure Telegram (bot token, allowlist) via `zeroclaw onboard` or config.
4. **Run:** Start Qualex (if not using auto_start), then run `zeroclaw channels start`. Send a message in Telegram; the reply comes from Qualex.

---

## 9. Files changed (checklist)

| Path | Change |
|------|--------|
| `src/config/schema.rs` | `QualexConfig` (all fields including auto_start, start_command, working_dir); `Config.qualex`; defaults; test import fix |
| `src/config/mod.rs` | Re-export `QualexConfig` |
| `src/tools/qualex_completion.rs` | **New** — QualexCompletionTool (login + completions) |
| `src/tools/mod.rs` | Register qualex_completion when qualex.enabled; test |
| `src/channels/mod.rs` | `qualex_telegram_only` on context; `run_qualex_telegram_only`; Telegram fast path in process_channel_message; `maybe_spawn_qualex_backend`; call from start_channels; all context initializers updated |
| `src/onboard/wizard.rs` | `setup_qualex_optional`; wizard and channels-repair use it; QualexConfig in wizard with new fields; Password for password input; no URL prompt (fixed localhost:3341) |
| `docs/QUALEX_TELEGRAM_CHANGES.md` | **New** — this file |

---

*Summary: Telegram messages, when Qualex is enabled, are answered only by Qualex (login + completions). Config and wizard support Qualex credentials and optional auto-start of the Qualex backend. CLI behavior is unchanged.*
