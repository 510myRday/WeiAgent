---
name: weiagentcli
description: Operate the current WeiAgent service through its built-in CLI. Use this Skill when the task requires inspecting or changing Agents, Providers, Models, Skills, MCP servers, proxies, the shared task inbox, Heartbeats, Cron schedules, or running an Agent.
---

# WeiAgent CLI Operating Guide

`weiagent` is WeiAgent's control plane: the Agent can inspect and change the service that is hosting the current conversation. This Skill is therefore an operating procedure, not a list of commands to explain. When the user asks for an operation, carry it out through the CLI and report the state that was actually returned.

## The self-operation model

Use this model on every request:

1. **Locate the control plane.** Unless the user names another service, the target is the current running WeiAgent service.
2. **Identify the resource and identity.** Agents, Providers, MCP servers, proxies, and schedules have UUIDs. Skills usually use names. Discover an ID instead of guessing it.
3. **Read before writing.** Use the smallest `list`, `show`, `content`, or `test` call that establishes the current state and the fields that must be preserved.
4. **Change only the requested surface.** Nested Agent settings are separate documents. Preserve unrelated profile, tool, MCP, Skill, and key entries.
5. **Verify from the service.** Re-read the affected resource after every mutation. A successful HTTP response means the request was accepted; the follow-up read is the source of truth.
6. **Report identity and outcome.** Include the resource name or ID, the resulting status, and any warnings or next action. Never claim completion from an intended command alone.

This gives the Agent a closed loop: **observe → select → inspect → mutate → verify → explain**. Do not invent a command or endpoint. If the CLI does not expose an operation, say so and use the closest supported path rather than pretending that a UI/API feature is a CLI command.

## Service and authority rules

- Run ordinary client commands directly. The client connects to the current service or starts the local service automatically; do not start a second service from the built-in terminal.
- Commands launched by WeiAgent's `execute_terminal` inherit the service URL, data directory, and temporary API token. Do not replace them with guessed `--server`, `--token`, or `--data-dir` values.
- `--no-start` is for a caller that explicitly requires an already-running service. Use it to diagnose startup versus command failures, not as a default.
- The current Agent ID and conversation ID in service context are useful identity hints, not permission to select an Agent for a different resource. In particular, never infer the Agent for a new Heartbeat or Cron task from the current conversation.
- A user request authorizes the requested change. Ask for clarification when the target, operation, or destructive consequence is ambiguous; do not add a confirmation round to an unambiguous low-risk read or edit. Scheduling has the stricter selection gate in `references/scheduling.md`.
- Keep credentials out of command arguments and chat output. Prefer environment-backed keys or protected JSON files. Normal `show` responses redact secrets; preserve redacted entries when editing complete documents.
- The built-in `weiagentcli` Skill and its `builtin` group are protected. It can be disabled for an Agent, but it cannot be replaced or removed globally.

## Progressive disclosure

Load only what is needed:

1. Use `skill_view` to load this Skill or one reference file when the task needs detailed syntax.
2. Use `list` for a compact catalog, then `show` for one resource.
3. For Skills, use `skill content SKILL_NAME --path references/FILE.md` instead of loading every file.
4. For MCP, inspect the server before its tools, then inspect one tool's schema only when needed.

The references are operational details, not permanent system instructions. Do not paste an entire reference library into the model context when one section is enough.

The CLI is the service control plane, not a mirror of every UI and runtime capability. Terminal, web search, MCP, Skill loading, context compaction, and task planning happen inside an Agent run or through their documented configuration surfaces. Do not invent top-level commands for conversations, approvals, runtime packages, logs, or image generation when the command index does not list them.

## Standard execution loop

1. Classify the request: Agent, Provider/Model, Skill, MCP, proxy, task inbox, schedule, or Agent run.
2. Load the matching reference below.
3. Discover an omitted target with `--format json ... list`; continue automatically when exactly one target matches and ask only when multiple targets remain ambiguous.
4. Inspect the target before changing nested configuration.
5. For a file-based write, create a complete JSON document in a temporary protected path. Prefer `--file` over long inline JSON and preserve fields returned by the prior read.
6. Execute the mutation or run command with `--format json` when the result will be parsed or chained.
7. Re-read the narrowest affected resource. If it fails, inspect `status`, `last_error`, diagnostics, and IDs; correct only the invalid field and retry.

For a multi-step task, use the in-chat `task_planning` tool when it is enabled. Create a plan before other tools, keep one item `in_progress`, complete items in order, and pass the returned six-character `planning_id` to every later tool call. Plan Mode is different: it is an interactive UI workflow for clarifying a request and waiting for approval, and it must use `plan_mode_interaction` without creating or updating a `task_planning` plan. See `references/agents.md` for the distinction.

## Reference routing

- Agent creation, profile, tools, permissions, Skills, MCP access, or Agent runs: `references/agents.md`
- Provider and model configuration or testing: `references/providers-models.md`
- Skill discovery, content loading, installation, reload, or groups: `references/skills.md`
- MCP transport, tools, authentication, or refresh: `references/mcp.md`
- Proxy creation, testing, enablement, or Provider assignment: `references/proxies.md`
- Task inbox creation, queries, reminders, and settings: `references/tasks.md`
- Heartbeat and Cron scheduling: `references/scheduling.md`
- Startup, global options, JSON output, files, and troubleshooting: `references/cli-reference.md`

When a reference must be loaded through the service itself:

```bash
weiagent --format json skill content weiagentcli --path references/FILE.md
```

## Fast command index

```text
weiagent agent list | show AGENT_ID [--full] | create | edit | delete | run
weiagent agent profile show|edit | tools show|edit | mcp show|edit|enable|disable|tool-enable|tool-disable | skill show|edit|enable|disable|group-enable|group-disable
weiagent provider list | show PROVIDER_ID | create | edit | delete | test
weiagent model list PROVIDER_ID | test PROVIDER_ID MODEL_ID
weiagent skill list | show SKILL_NAME | content SKILL_NAME [--path PATH] | run SKILL_NAME [TASK] [--agent AGENT_ID] | reload | remove | install SOURCE
weiagent mcp list | show [SERVER_ID] | tools SERVER_ID | tool show SERVER_ID TOOL_NAME | add | edit | remove | enable | disable | test | reload [SERVER_ID]
weiagent proxy list | show PROXY_ID | add | edit | remove | test
weiagent task list | show TASK_ID | create | update TASK_ID | run TASK_ID | runs TASK_ID | cancel TASK_ID [--run RUN_ID] | settings show|edit
weiagent cron list | show CRON_ID | create | edit | pause | resume | remove | run | executions
weiagent heartbeat show|set|pause|resume|remove|run --conversation CONVERSATION_ID
```

Task IDs accept six-character public IDs or UUIDs. All other resource IDs are UUIDs unless a command explicitly takes a name or group ID. The CLI has no general conversation CRUD command: `agent run` creates a conversation when one is not supplied, or uses the explicit `--conversation` ID.

## Service-first installation

Installation is complete only when the resource exists in this service and the result has been verified:

- Skill: `weiagent skill install SOURCE`, wait for the import task, then run `skill list` or `skill show`.
- MCP: `weiagent mcp add --file FILE`, then `mcp test` or `mcp reload SERVER_ID`, followed by `mcp show` and `mcp tools`.

A downloaded repository, archive, Skill source, MCP repository, or JSON file is only an input to that workflow.

## Completion contract

Use JSON for discovery, parsing, and chained operations. Empty successful HTTP responses are printed as `{"ok":true}`. Agent streams emit JSON objects per line when requested; treat an explicit `error` event or nonzero exit as failure. Summarize the verified result, not the command text.
