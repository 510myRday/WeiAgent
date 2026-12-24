# Task inbox

Use the existing `execute_terminal` tool to run `weiagent` CLI commands. There is no dedicated task function call.

## When to create a task

Create a task only when the user explicitly asks to remember something, add a task, or arrange an action. Do not create tasks from ordinary conversation. If the user merely mentions a plan, confirm whether they want a task first.

Leave unscheduled tasks open until the user confirms completion. The service closes a one-time task on successful execution and keeps repeating tasks scheduled. The CLI supports create, update, list, show, run, runs, and cancel. It has no completion command.

## Time and delivery

- The service records the creation time and links tasks created through an Agent terminal to their original conversation.
- A one-time run accepts RFC3339 with an offset, local YYYY-MM-DD HH:MM[:SS] or YYYY-MM-DDTHH:MM[:SS], or YYYY-MM-DD for 09:00 local time.
- Resolve relative times such as “tomorrow at 9” to an absolute date and time in the user’s timezone. Use RFC3339 with an explicit offset when the user and CLI host may differ. Ask for clarification if the date/time/timezone is ambiguous; an unambiguous request does not need a separate confirmation round.

Tasks are shared across conversations. Use automatic execution only on explicit request, with a user-selected Agent or group. For an existing task, update its sequence number. Never create a second Cron or Heartbeat for that same request.

Choose one of `--run-at`, `--cron` or `--interval` to replace the schedule. The new plan enables automatic execution, uses fresh conversations unless `--run-conversation` is given, and resets result notifications. Inspect the current plan before replacing it. Use `--clear-schedule` to remove only its timer and execution options. Verify `schedule.enabled` and `schedule.next_at` with `task show`. For recurring tasks, the user's `/done` completes one occurrence. Ending the series is available in the task editor.

## Commands

```bash
weiagent --format json task list --view inbox --search "report" --limit 100 --offset 0
weiagent --format json task show 3
weiagent --format json task create --title "Send report" --notes "Include totals" --instruction "Draft the report" --executor-agent AGENT_UUID
weiagent --format json task update 3 --executor-group GROUP_UUID --cron "0 16 * * 5" --timezone "+08:00"
weiagent --format json task update 3 --executor-agent AGENT_UUID --run-at "2030-01-04 09:00"
weiagent --format json task update 3 --executor-agent AGENT_UUID --interval 30m --run-conversation CONVERSATION_UUID
weiagent --format json task update 3 --title "Send final report"
weiagent --format json task update 3 --clear-executor-agent
weiagent --format json task run 3 --agent AGENT_UUID --instruction "Focus on the key totals"
weiagent --format json task runs 3
weiagent --format json task cancel 3
weiagent --format json task cancel 3 --run RUN_UUID
```

List views are `automatic` (enabled automatic tasks), `inbox` (default, other unfinished tasks), `done`, and `all`. The additional `today` query spans both unfinished categories. Limits must be 1–500 (default 100); offset defaults to 0. Show, update, run, runs, and cancel accept a positive sequence number such as `3` or `#3`. Update sends only supplied fields. Clear flags send null and conflict with the corresponding set flag. The CLI accepts only `open` for status updates. It rejects `done` before sending a request. Reopen a completed task with `task update SEQ --status open` before running it again. Execution result notifications use each task’s own notification channel.

## Managed execution

- `task run SEQ` starts a managed run, reusing the configured conversation if present. It returns a run record immediately with `id`, `status`, `agent_id`, `conversation_id`, and `instruction`; execution continues in the background.
- The executor is selected in this order: `--agent`, the task's `executor_agent_id`. If the command reports that no execution agent is configured, pass the current Agent SEQ from the WeiAgent Service Context with `--agent`, or ask the user which Agent should run it.
- `task runs SEQ` lists recent executions newest first with statuses `running`, `completed`, `failed`, or `cancelled`, plus `error` and `output_preview`. A successful one-time run completes its task. Repeating runs keep the next occurrence. Running a repeating task manually does not consume its next scheduled run.
- `task cancel SEQ` cancels the task's current running execution; `task cancel SEQ --run RUN_UUID` cancels a specific run. Verify with `task runs SEQ` and `task show SEQ` afterwards. Cancelling an execution never marks the task done.
- Do not claim an execution finished without checking `task runs SEQ`. Report the run SEQ, status, executor, and any error or next step.

## Recommended workflow

For creating a task:

1. Confirm the requested title and any execution schedule. Resolve relative times and clarify ambiguities.
2. Create the task with --format json.
3. Run task show SEQ and verify the title and any requested schedule.
4. Report the SEQ, title and next execution time, if applicable, in the user's timezone.

For executing a task at the user's explicit request:

1. Run `task show SEQ` and `task runs SEQ` to confirm the task is not done and has no running execution.
2. Run `task run SEQ`, adding `--agent` only when the user names an Agent or no executor is configured, and `--instruction` only when the user gives extra guidance for this run.
3. Verify the returned run record and report the run SEQ, executor, and that it is running in the background. Do not wait indefinitely or mark the task done.

For cancelling an execution at the user's explicit request:

1. Run `task cancel SEQ` (or pass `--run RUN_UUID` to target a specific run).
2. Run `task runs SEQ` and `task show SEQ` to verify the run is `cancelled` and the task status is unchanged.
