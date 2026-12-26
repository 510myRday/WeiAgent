# Shared tasks and quick notes

Use `execute_terminal` and the WeiAgent CLI. A runtime `task_planning` step, a delegated group assignment, a queued chat message and a saved task have separate lifecycles. Persist only what the user wants saved.

## Pick the right record

| Intent | Save | What happens |
| --- | --- | --- |
| “随手记一下这个想法” | `note create --file NOTE.json` | Stores text without an executor, completion state or timer. |
| “加个待办，买牛奶” | `task create --title "买牛奶"` | Open to-do, checked off by the user in Tasks or via `/done`. |
| “做一个随时能跑的周报任务” | `task create` with one executor | A reusable manual task. Saving it does not run it. |
| “让周报小组每周五下午四点汇总” | `task create` with one executor and one rule | Scheduled task. Verify the next occurrence. |
| “把刚才那条改成定时任务” | `task update SEQ` | Convert the same item and preserve its history. |
| “现在执行第 3 号任务” | Inspect task 3, then `task run 3` if executable | One manual execution. The saved schedule is unaffected. |

For “提醒我”, distinguish a plain to-do from timed execution and result delivery. To-dos have no due-time alarm. Resolve missing execution and delivery choices before promising a timed notification. Avoid duplicate tasks, Cron jobs or Heartbeats for the same request.

## Find the existing record

```bash
weiagent --format json task summary
weiagent --format json task list --view all --search "周报" --limit 100 --offset 0
weiagent --format json task show 3
weiagent --format json task runs 3 --limit 10
```

Tasks are shared across conversations. Use a positive `seq` such as `3` (quote `"#3"` in shells). Task runs have UUIDs. Match a unique task by title, executor and schedule before editing. Search checks title and notes. List limit is 1–500, default 100. Use offset for more.

- `inbox` (default) shows open to-dos. `done` shows checked to-dos. `todo` includes both.
- `manual` includes `manual_with_runs` and `manual_without_runs`. An execution record need not be successful.
- `scheduled` includes `automatic` (enabled), `paused` and `ended`.
- `today` shows unfinished items created today or with an enabled occurrence today, using the host's local day. `all` includes all types and states.

## Create a task

Resolve one saved executor with `agent list` or [group list](groups.md). If the user only names a group, use its group ID. Do not substitute its lead. A new to-do needs no executor. A manual or scheduled task needs one. Use `--notes` for context the executor should always receive and `--instruction` for reusable execution guidance. Title is required (1–200 characters), notes allow 20,000 and guidance allows 100,000.

A new schedule is enabled by default. For a paused schedule, pass `--schedule-enabled false` in the same create or update command as the rule. Each example below creates a separate item. Substitute real IDs, future times and the intended timezone. Use only the command that matches the request.

```bash
weiagent --format json task create --title "确认发票" --notes "核对金额"
weiagent --format json task create --title "整理周报" --executor-agent AGENT_ID --notes "汇总本周进展" --instruction "按项目列出风险"
weiagent --format json task create --title "复核发布清单" --executor-group GROUP_ID --run-at "2030-01-04T09:00:00+08:00"
weiagent --format json task create --title "月报" --executor-group GROUP_ID --cron "0 9 1 * *" --timezone "+08:00" --notify-channel CHANNEL_ID
weiagent --format json task create --title "检查进度" --executor-agent AGENT_ID --interval 30m --run-conversation CONVERSATION_ID
```

- **Once** uses `--run-at` with RFC3339 and an explicit offset. Local `YYYY-MM-DD HH:MM[:SS]` or `YYYY-MM-DDTHH:MM[:SS]` uses the CLI host timezone. A bare date means 09:00 local. Resolve relative dates using the user's timezone. Ask about ambiguous times.
- **Calendar** uses five-field `--cron` with a fixed offset. Pass `--timezone` whenever specifying or changing the expression, including edits. Omitting it uses the CLI host's current offset. See [scheduling](scheduling.md).
- **Interval** uses seconds or `s`, `m`, `h`, `d` suffixes, from 60 seconds to 30 days. Use calendar rules for monthly or wall-clock times.
- **Context** defaults to a fresh execution conversation per run. `--run-conversation` binds a matching existing conversation from `agent conversations AGENT_ID` or `group conversations GROUP_ID`. The inherited `WEIAGENT_CONVERSATION_ID` records the source of creation only. A group conversation cannot be reused as its lead's private chat.
- **Delivery** is optional. Select a [valid notification channel](channels.md) explicitly with `--notify-channel CHANNEL_ID`. Inspect `execution_conversation_id` and `notify_channel_id` for manual tasks. Inspect `schedule.conversation_id` and `schedule.notify_channel_id` for scheduled tasks.

## Edit the existing task

These examples are independent. Run `task show SEQ` first. Omitted fields normally stay unchanged. A timer edit preserves a pause and keeps the existing delivery and context unless changed. Switching executor drops a prior conversation binding. Supply a matching new one when needed. Review retained delivery before changing which agent produces results.

```bash
weiagent --format json task update 3 --title "周报终稿" --notes "包含里程碑"
weiagent --format json task update 3 --executor-group GROUP_ID
weiagent --format json task update 3 --cron "0 16 * * 5" --timezone "+08:00"
weiagent --format json task update 3 --run-conversation CONVERSATION_ID --notify-channel CHANNEL_ID
weiagent --format json task update 3 --clear-run-conversation --clear-notify-channel
weiagent --format json task update 3 --schedule-enabled false
weiagent --format json task update 3 --schedule-enabled true
weiagent --format json task update 3 --clear-schedule
weiagent --format json task update 3 --clear-schedule --clear-executor
weiagent --format json task update 3 --status open
```

- Assigning an executor to a to-do makes it manual. Adding a rule makes it scheduled. When starting from a to-do, include the executor in the same scheduling command.
- Clearing the rule keeps the executor and converts the task to manual. Clearing both converts it to an open to-do. `--clear-executor-agent` is the original spelling of `--clear-executor` and clears either executor. A running task cannot change type.
- Only to-dos can be reopened with `--status open`. Leave check-off to the user. For an ended one-time schedule, convert to manual before assigning a new future rule. A manual retry is also possible.
- Pause controls future occurrences. Cancel stops a current run. Verify `kind`, `status`, both executor fields, bindings, `schedule.rule`, `schedule.enabled` and `schedule.next_at`. Report the next occurrence in the user's timezone only for an active schedule.

### Example: pause a monthly group task and configure Feishu

For “把 #17 改为月报组每月 1 日上午 9 点执行，通知我的飞书私聊，先暂停”, verify the group and a valid owner-only Feishu channel. Given Shanghai time, apply the change in one update:

```bash
weiagent --no-start --format json task show 17
weiagent --no-start --format json task update 17 --executor-group GROUP_ID --cron "0 9 1 * *" --timezone "+08:00" --notify-channel CHANNEL_ID --schedule-enabled false
weiagent --no-start --format json task show 17
```

Verify the group, channel and `schedule.enabled=false`. A paused rule can still have a cached `next_at`. If the user asks how to run it manually, explain that sending `/run #17` to the bound bot starts one run and leaves the timer paused. Do not execute a demonstration on their behalf.

## Execute, inspect or cancel

```bash
weiagent --format json task run 3
weiagent --format json task run 3 --group GROUP_ID --conversation GROUP_CONVERSATION_ID --instruction "只列风险"
weiagent --format json task run 3 --agent AGENT_ID
weiagent --format json task runs 3
weiagent --format json task runs 3 --before RUN_ID --limit 20
weiagent --format json task cancel 3
weiagent --format json task cancel 3 --run RUN_ID
```

Check for a running execution first. A to-do must be converted with the user's selected executor. For manual and scheduled tasks use the saved defaults unless a one-run override was requested. A nonblank run instruction replaces default guidance for that run. The title and notes still reach the executor. A saved conversation still applies to an executor override unless `--conversation` replaces it. A mismatched or busy conversation fails. Never silently reroute to a different chat.

A run returns immediately. Track the returned `id` in newest-first `task runs` (up to 100 per page). Report `trigger_type`, `group_id` or `agent_id`, `conversation_id`, `status`, `output_preview` and `error` as relevant. A group run includes delegated work. Inspect the terminal status before claiming success. A consumed one-time timer ends even on failure or cancellation. Recurring rules retain their next occurrence. Recheck the task after cancellation.

To remove a task on explicit request, verify the sequence number, title and run state first. `weiagent --format json task delete 3` deletes the record, its schedule and run history. Use pause, cancellation or conversion when the user wants to keep history. Verify removal with the task list.

## Quick notes (随手记)

```bash
weiagent --format json note list --search "灵感" --limit 24 --offset 0
weiagent --format json note show NOTE_ID
weiagent --format json note create --file NOTE.json
weiagent --format json note edit NOTE_ID --version 2 --file NOTE.json
weiagent --format json note delete NOTE_ID --version 2
```

The JSON file contains only note fields, e.g. `{"title":"灵感","content":"下次试试按主题整理"}`. At least one must be nonblank. Title allows 120 characters and content 50,000. List returns metadata. Read the full note and use its current UUID and `version` for edits or requested deletion. Edit replaces both fields. Preserve unrelated text. On conflict re-read and reconcile changes before retrying.
