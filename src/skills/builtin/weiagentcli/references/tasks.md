# Task inbox

Use the existing `execute_terminal` tool to run `weiagent` CLI commands. There is no dedicated task function call.

## When to create a task

Create a task only when the user explicitly asks to remember something, remind them, add a task, or arrange an action. Do not create tasks from ordinary conversation. If the user merely mentions a plan, confirm whether they want a task first.

Never mark a task completed on the user's behalf. Completion must be confirmed by the user in the task page or with `/done`. The CLI supports create, update (open or doing), list, show, run, runs, cancel, and settings; it cannot set done and has no completion command.

## Time and delivery

- `due_at` is a deadline only; it does not send a notification.
- `remind_at` sends a reminder to the channels selected in task settings when it becomes due. Set it whenever the user wants a reminder. If no channel is selected, due reminders are not delivered.
- The daily digest defaults to 21:30 and lists today's and overdue tasks. Its time can be changed, or the digest disabled, in task settings. It is delivered to the same selected channels as task reminders.
- The CLI accepts RFC3339 with an offset, local `YYYY-MM-DD HH:MM[:SS]` / `YYYY-MM-DDTHH:MM[:SS]`, or a local date-only `YYYY-MM-DD`. A date-only deadline means 23:59 local time; a date-only reminder means 09:00 local time. It sends UTC RFC3339; the service returns UTC RFC3339.
- Resolve relative times such as “tomorrow at 9” to an absolute date and time in the user’s timezone. Use RFC3339 with an explicit offset when the user and CLI host may differ. Ask for clarification if the date/time/timezone is ambiguous; an unambiguous request does not need a separate confirmation round.

Tasks belong to the user's inbox in the current service instance and are shared across conversations. They are not bound to an Agent or conversation. `executor_agent_id` only selects the executor when the user asks AI to execute the task.

## Commands

```bash
weiagent --format json task list --view inbox --search "report" --limit 100 --offset 0
weiagent --format json task show ABC123
weiagent --format json task create --title "Send report" --notes "Include totals" --due-at "2026-12-20 18:00" --remind-at "2026-12-20 09:00" --instruction "Draft the report" --executor-agent AGENT_UUID
weiagent --format json task update ABC123 --status doing --title "Send final report" --remind-at "2026-12-20T09:00:00+08:00"
weiagent --format json task update ABC123 --clear-due-at --clear-remind-at --clear-executor-agent
weiagent --format json task run ABC123 --agent AGENT_UUID --instruction "Focus on the key totals"
weiagent --format json task runs ABC123
weiagent --format json task cancel ABC123
weiagent --format json task cancel ABC123 --run RUN_UUID
weiagent --format json task settings show
weiagent --format json task settings edit --daily-digest-enabled --daily-digest-time 21:30 --reminder-channel CHANNEL_UUID
weiagent --format json task settings edit --daily-digest-disabled --clear-reminder-channels
```

List views are `today`, `inbox` (default), `done`, and `all`. Limits must be 1–500 (default 100); offset defaults to 0. Show, update, run, runs, and cancel accept a six-character public ID or UUID. Update sends only supplied fields. Clear flags send null and conflict with the corresponding set flag. Status accepts only `open` or `doing`; `done` fails before any request. Reopen a completed task with `task update ID --status open` before running it again. `task settings edit` requires at least one option and merges it with the current settings. `--reminder-channel` may be repeated or comma-separated and replaces the notification channel list; `--clear-reminder-channels` clears it and turns task notifications off. Task reminders and the daily digest are delivered only to the selected channels.

## Managed execution

- `task run ID` starts a managed Agent run in a new conversation and marks the task `doing`. It returns a run record immediately with `id`, `status`, `agent_id`, `conversation_id`, and `instruction`; execution continues in the background.
- The executor is selected in this order: `--agent`, the task's `executor_agent_id`. If the command reports that no execution agent is configured, pass the current Agent ID from the WeiAgent Service Context with `--agent`, or ask the user which Agent should run it.
- `task runs ID` lists recent executions newest first with statuses `running`, `completed`, `failed`, or `cancelled`, plus `error` and `output_preview`. A completed run leaves the task `doing` until the user confirms completion; failed or cancelled runs return it to `open`.
- `task cancel ID` cancels the task's current running execution; `task cancel ID --run RUN_UUID` cancels a specific run. Verify with `task runs ID` and `task show ID` afterwards. Cancelling an execution never marks the task done.
- Do not claim an execution finished without checking `task runs ID` or `task show ID`. Report the run ID, status, executor, and any error or next step.

## Recommended workflow

For creating a task:

1. Establish the user's explicit request, title, and any deadline or reminder. Resolve relative times and clarify ambiguities.
2. Create the task with `--format json`.
3. Run `task show ID` and verify the returned title, deadline, and reminder.
4. Report the ID, title, and reminder time in the user's timezone. If no reminder was requested, explain that a deadline alone sends no notification.

For executing a task at the user's explicit request:

1. Run `task show ID` and `task runs ID` to confirm the task is not done and has no running execution.
2. Run `task run ID`, adding `--agent` only when the user names an Agent or no executor is configured, and `--instruction` only when the user gives extra guidance for this run.
3. Verify the returned run record and report the run ID, executor, and that it is running in the background. Do not wait indefinitely or mark the task done.

For cancelling an execution at the user's explicit request:

1. Run `task cancel ID` (or pass `--run RUN_UUID` to target a specific run).
2. Run `task runs ID` and `task show ID` to verify the run is `cancelled` and the task returned to `open` unless it was already done.
