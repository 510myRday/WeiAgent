# Task inbox

Use the existing `execute_terminal` tool to run `weiagent` CLI commands. There is no dedicated task function call.

## When to create a task

Create a task only when the user explicitly asks to remember something, add a task, or arrange an action. Do not create tasks from ordinary conversation. If the user merely mentions a plan, confirm whether they want a task first.

To-dos have no executor. Only the user can check them off in the task page or with `/done`. Manual tasks have an executor and can run repeatedly on demand. Scheduled tasks have an executor and a timer. Only manual and scheduled tasks support `task run`. A manual run never changes a timer.

## Time and delivery

- The service records the creation time and links tasks created through an Agent terminal to their original conversation.
- A one-time run accepts RFC3339 with an offset, local YYYY-MM-DD HH:MM[:SS] or YYYY-MM-DDTHH:MM[:SS], or YYYY-MM-DD for 09:00 local time.
- Resolve relative times such as “tomorrow at 9” to an absolute date and time in the user’s timezone. Use RFC3339 with an explicit offset when the user and CLI host may differ. Ask for clarification if the date/time/timezone is ambiguous; an unambiguous request does not need a separate confirmation round.

Tasks are shared across conversations. Use automatic execution only on explicit request, with a user-selected Agent or group. For an existing task, update its sequence number. Never create a second Cron or Heartbeat for that same request.

Use `--run-at`, `--cron` or `--interval` to set a schedule. A new schedule starts enabled. Changing a paused schedule leaves it paused. A replacement rule starts with a fresh conversation and no notification channel unless configured. Use `--run-conversation` to select a conversation for a manual task or a new rule. Inspect the existing task before replacing a rule.

Use `task update SEQ --schedule-enabled false` to pause or `--schedule-enabled true` to resume. Pausing leaves any current run alone. Verify `schedule.enabled` and `schedule.next_at`. Use `--clear-schedule` to switch to a manual task or combine it with `--clear-executor-agent` to switch to a to-do. Conversion preserves history.

## Commands

```bash
weiagent --format json task list --view inbox --search "report" --limit 100 --offset 0
weiagent --format json task show 3
weiagent --format json task create --title "Send report" --notes "Include totals" --instruction "Draft the report" --executor-agent AGENT_UUID
weiagent --format json task update 3 --executor-group GROUP_UUID --cron "0 16 * * 5" --timezone "+08:00"
weiagent --format json task update 3 --executor-agent AGENT_UUID --run-at "2030-01-04 09:00"
weiagent --format json task update 3 --executor-agent AGENT_UUID --interval 30m --run-conversation CONVERSATION_UUID
weiagent --format json task update 3 --title "Send final report"
weiagent --format json task update 3 --schedule-enabled false
weiagent --format json task run 3 --agent AGENT_UUID --instruction "Focus on the key totals"
weiagent --format json task runs 3
weiagent --format json task cancel 3
weiagent --format json task cancel 3 --run RUN_UUID
```

List views include `all`, `manual`, `scheduled` and `todo`. Filter schedules with `automatic`, `paused` or `ended`. Use `inbox` (the CLI default) for unfinished to-dos and `done` for completed to-dos. The `today` query spans all types. Limits are 1–500 (default 100), with offset 0 by default. Use a positive sequence number such as `3` or `#3`. Only to-dos accept `task update SEQ --status open`. The CLI cannot mark a to-do done.

## Managed execution

- `task run SEQ` starts a managed run, reusing the configured conversation if present. It returns a run record immediately with `id`, `status`, `agent_id`, `conversation_id`, and `instruction`; execution continues in the background.
- Use the configured agent or group unless the user specifies a different executor. To run a to-do, first obtain the requested executor and convert it to a manual task by assigning that executor.
- `task runs SEQ` lists recent executions newest first with run status, errors and output previews. A scheduled one-time run ends its timer on success, cancellation or failure. Inspect the run status for its actual outcome. Recurring schedules keep the next occurrence.
- `task cancel SEQ` cancels the current run. Use `task cancel SEQ --run RUN_UUID` to target a specific run.
- Do not claim an execution finished without checking `task runs SEQ`. Report the run SEQ, status, executor, and any error or next step.

## Recommended workflow

For creating a task:

1. Confirm the requested title and any execution schedule. Resolve relative times and clarify ambiguities.
2. Create the task with --format json.
3. Run task show SEQ and verify the title and any requested schedule.
4. Report the SEQ, title and next execution time, if applicable, in the user's timezone.

For executing a task at the user's explicit request:

1. Run `task show SEQ` and `task runs SEQ` to confirm the type supports execution and has no running execution.
2. Run `task run SEQ`, adding `--agent` only when the user names an Agent or no executor is configured, and `--instruction` only when the user gives extra guidance for this run.
3. Verify the returned run record and report the run SEQ, executor, and that it is running in the background. Do not wait indefinitely or mark the task done.

For cancelling an execution at the user's explicit request:

1. Run `task cancel SEQ` (or pass `--run RUN_UUID` to target a specific run).
2. Run `task runs SEQ` and `task show SEQ` to verify the run is `cancelled` and check any remaining schedule.
