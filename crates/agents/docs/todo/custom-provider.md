# TODO: direct API provider (`Provider::Api`)

Status: proposal, nothing implemented.

## Why

Today every workflow job runs a client CLI (`claude --print`, `codex exec --json`).
Calling the model API directly would give:

- billing per token, independent of CLI versions (no `help_args` / `required_flags` checks);
- always-valid JSON through structured outputs (`output_config.format`);
- any model per reviewer, e.g. a cheap `claude-haiku-5-5` for simple checks.

Cost: billed separately as API usage (Claude Console), not from the subscription.

## How Factory runs providers today

- `Provider` is `{ Codex, Claude }` in `core/src/clients/mod.rs`; each returns a
  `&'static dyn JobClient` (`core/src/clients/jobs.rs`).
- `JobClient` assumes an external program: prompt on stdin, JSON lines on stdout.
  Factory builds the result with `args()` and `event()`, saves `events.jsonl`,
  enforces timeout, output limit and Ctrl+C, and shows the transcript.

## Design

Make Factory its own small "CLI", so the rest of the pipeline stays unchanged.

1. **Hidden subcommand `factory api-job`** (same binary, new clap subcommand):
   - reads the prompt from stdin, `--model`, `--effort`, `--schema` from args;
   - sends `POST https://api.anthropic.com/v1/messages` with `reqwest` (already a dependency),
     headers `x-api-key: $ANTHROPIC_API_KEY`, `anthropic-version: 2026-10-21`;
   - uses `"stream": true` for long outputs, `output_config.effort`, and
     `output_config.format` with the schema from `JobRequest.schema`;
   - prints each event as one JSON line on stdout, the final structured answer last;
   - checks `stop_reason` (`refusal`, `max_tokens`) before reading content.
2. **`core/src/clients/api_jobs.rs`** with `impl JobClient for Api`:
   - `args()` -> `["api-job", "--model", ..., "--schema", ...]`;
   - `program` = `current_exe()` (as `features/agent_session/mod.rs` already does);
   - `event()` / `transcript()` parse our own simple event format;
   - `login()` -> "set `ANTHROPIC_API_KEY`";
   - `isolate()` -> nothing to isolate (no skills, MCP, memories over the API).
3. **Enum + config**: add `Provider::Api` to `Provider::ALL`; templates use
   `{"provider": "api", "model": "claude-sonnet-5-5"}`.

## Which roles

| Role | Single API call enough? |
|---|---|
| Reviewer, author, planner (read, return JSON) | Yes. Repo snapshot goes into the prompt, or add a `read_file` tool limited to the snapshot (a small tool loop). |
| Implementer (edits files in a worktree) | No. Needs a tool loop (`str_replace_based_edit_tool`, `bash`) plus a sandbox, i.e. a harness of our own. Keep Claude Code / Codex here. |

First version: allow `Api` only for read-only roles; a template with `api` for the
implementer is rejected.

## Watch out for

- Reviewers must see the code: whole snapshot in the prompt is expensive on big
  repos (prompt caching helps), otherwise a `read_file` tool loop is needed.
- Long outputs need streaming, or the request times out.
- Opus 5.5: thinking cannot be disabled, default effort is `medium`, forced
  `tool_choice` `any`/`tool` returns 400 (use `auto`).
- Places that may hard-code two providers: `Provider::ALL: [Provider; 2]`, the
  Team view picker in the TUI. Not checked yet.

## Estimate

One new file (~150-250 lines), one subcommand, enum extension. Most work is in
`event()` / `transcript()` and a test with a fixture program, like the existing providers.
