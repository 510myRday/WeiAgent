# Heartbeat and Cron scheduling

Run `weiagent` commands through `execute_terminal` with `--format json`.

Use [task schedules](tasks.md) for a new scheduled inbox task or to add automation to an existing task. The commands below manage compatible Cron and Heartbeat bindings. These are already visible in the task list. Do not duplicate them.

## Choose the operation and Agent

- **Heartbeat:** periodically run a prompt in one existing conversation, using its current Agent configuration. A busy conversation defers one pending execution until idle.
- **Cron:** run a recurring calendar schedule. Each execution creates a new conversation and uses the selected Agent's current model, tools, MCP, and Skills. Output stays in the execution conversation.

A new Heartbeat/Cron needs an explicitly selected Agent. Run `agent list` to resolve that selection. If the user already named an unambiguous Agent, retain it; otherwise present the available names (and IDs for duplicates) and ask for the Agent, operation type, and any missing timing/prompt together. Do not choose the current, built-in, first, or only Agent as a fallback. A selection supplied in the conversation does not need a second confirmation round.

For Heartbeat, use the existing conversation ID from service context only when it belongs to the selected Agent. Pass `--agent AGENT_ID` to `heartbeat set` so the CLI validates ownership. If it does not match, obtain an existing conversation for that Agent; do not silently create or substitute one. For an existing Heartbeat, `heartbeat list`/`show` identifies its bound Agent.

Cron's `--conversation` is an optional source reference validated against the selected Agent. It does not reuse that conversation for executions. Task-level provider/model/tool/MCP/Skill overrides are not supported; configure the Agent separately when requested.

## Cron

```bash
weiagent --format json cron list
weiagent --format json cron show CRON_ID
weiagent --format json cron create --agent AGENT_ID --schedule "0 9 * * 1-5" --timezone "+08:00" "PROMPT"
weiagent --format json cron create --agent AGENT_ID --schedule "*/15 * * * *" --conversation CONVERSATION_ID --prompt-file PATH
weiagent --format json cron edit CRON_ID --schedule "0 9 * * *"
weiagent --format json cron edit CRON_ID --prompt-file PATH
weiagent --format json cron pause CRON_ID
weiagent --format json cron resume CRON_ID
weiagent --format json cron run CRON_ID
weiagent --format json cron executions CRON_ID
weiagent --format json cron remove CRON_ID
```

Use five fields: minute, hour, day-of-month, month, day-of-week. Weekdays follow crontab: `0`/`7` = Sunday, `1` = Monday, `1-5` = Monday–Friday; names such as `MON-FRI` also work. If both day fields are restricted, either can match. For example, `0 9 1 * 1` runs on the first of the month and every Monday.

`--timezone` accepts a fixed `±HH:MM` offset, not an IANA zone, and does not follow daylight-saving changes. If omitted at creation, the service uses its host's current offset. Specify it when the user's timezone may differ. Resolve human time descriptions to the expression and offset; ask only when their meaning or timezone is unclear.

Create reads the prompt from stdin when no argument or `--prompt-file` is supplied. **Edit preserves the prompt when both are omitted**; a schedule-only edit does not read stdin.

## Heartbeat

```bash
weiagent --format json heartbeat list
weiagent --format json heartbeat show --conversation CONVERSATION_ID
weiagent --format json heartbeat set --conversation CONVERSATION_ID --agent AGENT_ID --interval 10m "PROMPT"
weiagent --format json heartbeat set --conversation CONVERSATION_ID --agent AGENT_ID --interval 10m --prompt-file PATH
weiagent --format json heartbeat pause --conversation CONVERSATION_ID
weiagent --format json heartbeat resume --conversation CONVERSATION_ID
weiagent --format json heartbeat run --conversation CONVERSATION_ID
weiagent --format json heartbeat executions --conversation CONVERSATION_ID
weiagent --format json heartbeat remove --conversation CONVERSATION_ID
```

There is at most one Heartbeat per conversation. `set` replaces its prompt and interval and enables it. Intervals accept seconds or `s`/`m`/`h`/`d` suffixes and must be between 60 seconds and 30 days. Set reads stdin when the prompt argument/file is omitted.

## Verify configuration and execution separately

After create/edit/set/pause/resume, re-read the resource. Report the bound Agent, enabled state, interval/expression, timezone where applicable, and next run time in the user's timezone. After removal, verify absence.

`cron run` and `heartbeat run` queue work for the scheduler; their accepted responses do not mean the work finished. Inspect `executions` and the task's status/error fields. Report a queued/running execution as pending, and a failed/cancelled execution with its error. Cron execution records include conversation IDs where output can be found.
