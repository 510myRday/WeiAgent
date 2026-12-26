# CLI Reference and Troubleshooting

This page describes the client transport and output contract shared by every resource command. Use the resource-specific references for request shapes.

## Startup modes

```bash
weiagent
weiagent serve
weiagent dev
```

The bare command and `serve` start the production service. `dev` starts the development service and frontend. Server options are available on `serve` and `dev`:

```text
--host HOST
--port PORT
--foreground
```

Client commands automatically connect to the default `http://127.0.0.1:18283` or start a local service. Override connection settings with global options:

```text
--server URL
--token TOKEN
--no-start
--data-dir PATH
--timeout SECONDS
```

The token can also come from `WEIAGENT_API_TOKEN`; the server URL can come from `WEIAGENT_SERVER_URL`.

The client accepts `--timeout SECONDS` (default `30`) for ordinary HTTP requests and stream connection setup. It does not impose a total duration on Agent execution streams. Global options may appear before the resource command. Token lookup uses `--token`, `WEIAGENT_API_TOKEN`, or the selected data directory's runtime token file.

## Output options

```text
--format human|json
--quiet
--verbose
--no-color
```

Use `--format json` whenever a result will be parsed or passed to another command. `--quiet` suppresses standard output, including JSON results, so leave it off for verification and parsing. `--verbose` and `--no-color` are accepted compatibility flags; they currently add no diagnostics or formatting behavior. Errors go to standard error and the process exits nonzero.

## File-based writes

CRUD commands accept `--file PATH` where the command declares it. The file must contain valid JSON. Prefer a complete document for nested settings and preserve fields not being changed.

Typical sequence:

```bash
weiagent --format json RESOURCE show ID
# create or update REQUEST.json
weiagent --format json RESOURCE edit ID --file REQUEST.json
weiagent --format json RESOURCE show ID
```

Use a temporary file for generated JSON. Do not put long JSON or credentials directly in command-line arguments.

When the prompt is omitted from `agent run`, `skill run`, `cron create`, or `heartbeat set`, the command reads it from stdin. Cron create/edit and Heartbeat set support `--prompt-file PATH`; Agent/Skill runs can take long prompts via stdin redirection. A Cron edit with no prompt argument/file preserves the existing prompt and does not read stdin. Do not put multiline instructions or secrets in shell history.

## Structured completion contract

Mutations that return an empty HTTP response are represented as `{"ok":true}`. Streamed Agent runs use one JSON object per line, for example:

```jsonl
{"event":"delta","text":"TEXT"}
{"event":"done","data":"ok"}
```

An Agent command waits for a terminal event in both output modes. A non-streaming JSON result contains `run_id`, `content`, and `status` (`completed` or `cancelled`). JSON streams include terminal `done`/`cancelled` events. Treat cancellation as unfinished work; an explicit `error` event or EOF without a terminal event exits nonzero. If the connection is lost, completion is unknown: do not blindly rerun the task.

## Common recovery loop

1. Re-run the narrowest `show` or `test` command with `--format json`.
2. Read `status`, `last_error`, diagnostics, and IDs from the result.
3. Correct only the invalid field in the source JSON.
4. Apply the edit or reload.
5. Verify again.

Use the returned HTTP/connection error for diagnostics. Use `--no-start` to distinguish a service startup problem from a command or API problem.

Look up conversations with `agent conversations AGENT_ID` or `group conversations GROUP_ID`. These are separate scopes. Use the matching conversation UUID when reusing context. There is no top-level `conversation` resource.

## Scheduling command output

Heartbeat and Cron commands are intended for machine-assisted operation. Use the global `--format json` option for every scheduling command that will be parsed or reported:

```bash
weiagent --format json cron list
weiagent --format json cron show CRON_ID
weiagent --format json heartbeat show --conversation CONVERSATION_ID
```

After creating, editing, pausing, resuming, running, or removing a schedule, re-run the narrowest `show` or `list` command and use the returned JSON as the source of truth.

## Important path rules

- Skill content paths are relative to the Skill directory, such as `references/agents.md`.
- JSON file paths are resolved by the local shell and may be absolute or relative to the current working directory.
- `--data-dir PATH` selects the service data directory for server startup and client token discovery.
