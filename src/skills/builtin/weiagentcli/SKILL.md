---
name: weiagentcli
description: Inspect and operate the running WeiAgent service through its built-in CLI for Agents, Providers and Models, Skills, MCP servers, proxies, the shared task inbox, Heartbeats, Cron schedules, and Agent runs. Use for WeiAgent service operations, not general shell work or unrelated application configuration.
---

# WeiAgent service operations

Use `weiagent` through `execute_terminal` to carry out the requested operation. Unless the user names another service, operate on the service hosting this conversation. Report returned state and actual execution results.

## Connection and scope

- Terminal commands inherit `WEIAGENT_SERVER_URL`, `WEIAGENT_API_TOKEN`, and the service data directory. Keep those settings; do not guess replacement connection values or start a second service. Ordinary client commands connect or start the local service automatically. Use `--no-start` when an already-running service is required.
- Discover resource UUIDs with `list`; Skills use names, Skill groups use their returned group IDs, and inbox tasks accept positive task sequence numbers (for example #3). Current Agent/conversation IDs are identity hints. A new schedule needs an explicitly selected Agent; see the scheduling reference.
- A clear user request authorizes that change. Resolve missing targets or meaningful ambiguity in one clarification when possible; retain selections already supplied by the user.
- Keep credentials out of command arguments and output. Prefer environment-backed keys or protected JSON files. Provider and MCP reads redact secrets; their references explain how to preserve them during edits.
- The built-in `weiagentcli` Skill and `builtin` group cannot be removed or replaced globally. Its availability for an Agent follows that Agent's terminal tool setting and cannot be toggled independently.

## Execution loop

1. Load the reference for the requested resource below. Use `--help` on a command for additional flags; do not invent commands or endpoints.
2. Discover the target with `weiagent --format json RESOURCE list`, then read the narrowest relevant `show` or configuration section. An exact, unambiguous name can resolve to its ID automatically, subject to the schedule selection rule.
3. Preserve unrelated fields. Agent tools, MCP, and Skill reads contain `defaults`, `overrides`, and `effective`; edit **`overrides`**, not defaults or effective settings. Their file commands also accept a whole settings response and extract its overrides. Profile writes require all three workspace fields.
4. Apply the requested change, preferably using a protected JSON file for nested documents. Agent aggregate edits span several API requests; a server-side failure can leave earlier sections applied. Inspect those sections before retrying.
5. Re-read the affected resource to verify configuration. For a removal, verify absence with a list or an expected not-found response. For a run or installation, inspect execution status as well; acceptance does not establish completion.
6. Report the resource name/ID, verified result, and any failure or pending execution. Use JSON for parsing and chained operations; do not use `--quiet` when output is needed.

Load only the relevant Skill/reference via `skill_view`, or through the service:

```bash
weiagent --format json skill content weiagentcli --path references/FILE.md
```

When a tool requires `planning_id`, use the active plan in this conversation. If none exists, call `task_planning` with `action=create` and wait for its ID. Plan Mode uses `plan_mode_interaction` without a plan ID. See the Agent reference. Do not load unrelated references or repeat runtime protocols in ordinary chat output.

## References

- Agent lifecycle, profile, tools (including image generation and coding agents), access, and runs: [references/agents.md](references/agents.md)
- Provider/model registration, key pools, and tests: [references/providers-models.md](references/providers-models.md)
- Skill discovery, selective loading, installation, reload, groups, and access: [references/skills.md](references/skills.md)
- MCP configuration, tools, refresh, and authentication: [references/mcp.md](references/mcp.md)
- Proxy configuration, testing, and assignment: [references/proxies.md](references/proxies.md)
- Inbox tasks, schedules, and execution: [references/tasks.md](references/tasks.md)
- Heartbeat and Cron selection, binding, timezone, and execution: [references/scheduling.md](references/scheduling.md)
- Startup, global options, JSON output, files, and troubleshooting: [references/cli-reference.md](references/cli-reference.md)

## Installation and completion

Installation is complete when the resource exists in this service and has been verified:

- Skill: `weiagent skill install SOURCE` waits for the import task. A failed/cancelled import exits nonzero. Verify with `skill show SKILL_NAME` and load the installed content.
- MCP: `weiagent mcp add --file FILE`, then `mcp test SERVER_ID` or `mcp reload SERVER_ID`; inspect `mcp show SERVER_ID` and `mcp tools SERVER_ID`.

Downloaded repositories, archives, or JSON files are inputs to those workflows.

Empty successful HTTP responses print `{"ok":true}`. Agent runs wait for a terminal event even without `--stream`; JSON streaming emits one object per line. `error` and a stream ending without a terminal event fail the command. `cancelled` is a distinct terminal status, not completed work. Do not automatically repeat a mutation or run after a timeout or lost response: read its state first to avoid duplicate resources or executions.

There is no general conversation CRUD CLI. `agent run` creates a conversation or uses an explicit conversation belonging to that Agent. Runtime actions such as web search, terminal sessions, context compaction, and image generation use Agent tools and documented settings, not invented top-level CLI commands.
