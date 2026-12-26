---
name: weiagentcli
description: Operate the running WeiAgent service through its CLI. Use for creating and configuring agents and groups, grouped memos, manual and scheduled tasks, run history, WeChat and Feishu notifications, models, Skills, MCP and proxies. Applies to WeiAgent resources, not general shell work.
---

# WeiAgent service operations

Use `execute_terminal` to run `weiagent --no-start --format json …` against the service hosting this conversation unless the user identifies a different target. Keep the inherited server URL, data directory and API token. Include `--no-start` for the hosting service, even when a reference omits it. Never print credentials or start another server to work around a connection error.

## Choose the workflow

Load the relevant file with `skill_view`, for example `{"name":"weiagentcli","file_path":"references/tasks.md"}`. Continue truncated results with `offset`. The CLI equivalent is `weiagent --format json skill content weiagentcli --path references/tasks.md`.

- [Agents](references/agents.md) covers creating a specialist, selecting a registered chat model and unused avatar, writing its workspace, assigning tools, Skills and MCP, and running it.
- [Agent groups](references/groups.md) covers choosing a lead, selecting distinct subagents, changes to existing chats and looking up group conversations.
- [Memos and labels](references/memos.md) covers 任务 → 备忘录, including 随手记、笔记、资料、待办, creating groups, moving items and searching ungrouped records.
- [Tasks](references/tasks.md) covers 手动任务、定时任务, changing task type, execution context, delivery, pause, cancellation and history. Start here for reminders and recurring work.
- [WeChat and Feishu](references/channels.md) covers channel IDs, notification eligibility, destinations, slash commands and access limits.
- [Scheduling](references/scheduling.md) covers calendar expressions, time zones and existing Cron or Heartbeat bindings. Avoid scheduling the same job again through another interface.
- [Providers and models](references/providers-models.md), [Skills](references/skills.md), [MCP](references/mcp.md) and [proxies](references/proxies.md) cover discovery, configuration and verification.
- [CLI reference](references/cli-reference.md) covers connection, JSON, files, streaming and troubleshooting.

## Resolve intent before writing

- A request to do work now normally belongs to this turn. Use `task_planning` for a required runtime plan. Create a persistent item only when the user wants to save or arrange something. Use `memo` for notes, reference material and ordinary to-do items. Memos have no completion status or timer. A manual task has an executor. A scheduled task also has a timer.
- Use service IDs from `agent list`, `group list`, `channel list` and the relevant conversation list. Match unique names, clarify duplicates and retain explicit choices. The current agent and conversation tell you where the request came from. They do not automatically select an executor, a context to reuse or a notification recipient.
- For a new executable task, resolve the requested agent **or** group. If missing, show available choices and ask together with any unresolved timing or destination. Use the existing executor on edits unless the user wants to change it. A group keeps its own ID even when its lead changes.
- For a known positive task number, read `task show SEQ` directly. Otherwise use `task list --view all --search "TEXT"` to search titles and notes. The default task list includes manual and scheduled work. Search saved text separately with `memo list --search "TEXT"`. A run ID, queue position, conversation ID and task number serve different purposes.
- Apply only the requested changes. For replacement documents, read the current values first. Keep unrelated overrides, conversation bindings and notification settings. Use protected files for sensitive or multiline inputs. Never widen access or publish results to additional destinations without the user's direction.

## Verify the result

Re-read the resource. Report the name, identifier and relevant saved state in the user's language. A saved schedule, an accepted background run and a delivered result are different outcomes. Check `task runs SEQ` for the actual execution. If a response is lost, inspect current state before repeating any write.

For a Skill installation use `weiagent skill install SOURCE`, then verify its manifest and content in this service. For MCP use `weiagent mcp add --file FILE`, test or reload, and inspect available tools. Check the intended agent's effective access separately. The built-in `weiagentcli` belongs to the protected `builtin` group and follows terminal enablement.
