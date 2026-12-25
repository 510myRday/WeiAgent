# Agent Operations

An Agent is the unit that owns a model choice, workspace behavior, tool policy, MCP access, and Skill access. Read the compact Agent record first, then open only the section you need. The current conversation's Agent is a context hint; it is not an implicit target for a new scheduled task.

Use this reference for Agent lifecycle, behavior, tool settings, MCP access, Skill access, and Agent runs.

## Discovery and inspection

```bash
weiagent --format json agent list
weiagent --format json agent show AGENT_ID
```

The normal `show` response contains compact Agent metadata. Read only the section needed for the current task:

```bash
weiagent --format json agent profile show AGENT_ID
weiagent --format json agent tools show AGENT_ID
weiagent --format json agent mcp show AGENT_ID
weiagent --format json agent skill show AGENT_ID
```

Use the aggregate form only for a complete snapshot or final cross-section verification:

```bash
weiagent --format json agent show AGENT_ID --full
```

The aggregate response includes `agent`, `workspace`, `tools`, `mcp`, and `skills` sections and is intentionally larger than the section-specific reads.

Resolve an ID from the list by exact name when possible. Do not guess UUIDs.

## Create and edit an Agent

Small metadata changes can use flags. Avatar colors must be six-digit hex values such as `#22c55e`; the icon/color combination must be unique:

```bash
weiagent agent create --name "NAME" --description "DESCRIPTION" \
  --provider-id PROVIDER_ID --model MODEL_ID
weiagent agent edit AGENT_ID --name "NEW_NAME" --model MODEL_ID
# Add --full to agent edit when the complete post-edit document is needed.
weiagent agent edit AGENT_ID --model MODEL_ID --full
```

For a complete document, use `--file`:

```json
{
  "agent": {
    "name": "NAME",
    "description": "DESCRIPTION",
    "model_provider_id": "PROVIDER_ID",
    "model_id": "MODEL_ID",
    "avatar_icon": "bot",
    "avatar_color": "#22c55e"
  },
  "workspace": {
    "personality": "PERSONALITY",
    "memory": "MEMORY",
    "instructions": "INSTRUCTIONS"
  },
  "tools": {},
  "mcp": {"servers": [], "tools": []},
  "skills": {"skills": [], "groups": []}
}
```

```bash
weiagent agent create --file AGENT.json
weiagent agent create --file AGENT.json --full
weiagent agent edit AGENT_ID --file AGENT.json
```

Creation returns the new Agent ID and changed sections by default. Add `--full` when the complete post-creation document is needed. Delete an Agent with:

```bash
weiagent agent delete AGENT_ID
```

Creation applies the top-level Agent first and then applies any supplied profile, tools, MCP, and Skill documents. If a subdocument fails, the CLI attempts to remove the newly created Agent and returns the error. If cleanup also fails, the error includes the Agent ID for inspection and cleanup. Editing a complete document uses the same section boundaries; it does not mean that omitted sections should be invented.

Separate files are also supported: `--profile-file`, `--tools-file`, `--mcp-file`, and `--skills-file`. The CLI reads and checks all supplied local subdocuments before applying requests. Tools, MCP, and Skill sections accept either an override object or their complete read response (the CLI extracts `overrides`). A server-side rejection during editing can leave earlier sections applied: re-read changed sections before retrying.

## Profile and behavior

```bash
weiagent agent profile show AGENT_ID
weiagent agent profile edit AGENT_ID --file PROFILE.json
```

The profile file may contain either the workspace object directly or a wrapper:

```json
{
  "personality": "PERSONALITY",
  "memory": "MEMORY",
  "instructions": "INSTRUCTIONS"
}
```

When changing one field, first read the current profile and preserve the other two fields.

`personality`, `memory`, and `instructions` are workspace prompt inputs. They do not grant tools or bypass terminal permissions. Tool, MCP, and Skill access are controlled by their own sections.

## Built-in tool settings

```bash
weiagent agent tools show AGENT_ID
weiagent agent tools edit AGENT_ID --file TOOLS.json
```

The override shape supports `terminal`, `web_search`, `task_planning`, `image_generation`, and `coding_agent`. The read response contains `defaults`, `overrides`, and `effective`; change `overrides` and preserve every unrelated entry. File edits accept either that override object or the whole settings response:

```json
{
  "version": 1,
  "terminal": {
    "enabled": true,
    "permission_mode": "request_approval",
    "approval_grants": [],
    "default_timeout_ms": 30000,
    "allowed_cwd_roots": ["PATH"]
  },
  "web_search": {
    "enabled": true,
    "max_results": 8,
    "source_overrides": []
  },
  "task_planning": {
    "enabled": true,
    "progress_interval": 3
  },
  "image_generation": {
    "enabled": false
  },
  "coding_agent": {
    "enabled": false
  }
}
```

Submit the complete override document so unrelated grants and source overrides remain intact. Image generation binds through `provider_id` and `model_id` to an image Provider/model. Coding-agent configuration binds through `mcp_server_id` to the configured T3 Code MCP server and may include `project_id`, `provider_instance_id`, `model`, `runtime_mode`, `allow_full_access`, and `timeout_seconds`. Preserve these fields when editing other tools. `task_memory` is a legacy field and controls no current tool.

`request_approval` keeps ordinary terminal work inside configured roots and requests approval for expanded access; `full_access` removes that approval boundary and should be treated as a high-impact policy change. `approval_grants` are exact, context-bound grants with optional expiry, so do not fabricate or broaden them. Enabling a tool only makes it available to the Agent; the service still enforces its runtime policy.

## MCP access for one Agent

```bash
weiagent agent mcp show AGENT_ID
weiagent agent mcp enable AGENT_ID SERVER_ID
weiagent agent mcp disable AGENT_ID SERVER_ID
weiagent agent mcp tool-enable AGENT_ID SERVER_ID TOOL_NAME
weiagent agent mcp tool-disable AGENT_ID SERVER_ID TOOL_NAME
weiagent agent mcp edit AGENT_ID --file MCP_OVERRIDES.json
```

Read responses contain `defaults`, `overrides`, and `effective`. Edit the `overrides` object; the file command also accepts the entire response. The override shape is:

```json
{
  "servers": [
    {"server_id": "SERVER_ID", "enabled": true, "customized": true}
  ],
  "tools": [
    {"server_id": "SERVER_ID", "tool_name": "TOOL_NAME", "enabled": true}
  ]
}
```

The convenience commands read the current overrides and preserve unrelated entries. Use `edit` for a multi-item change, keeping every existing item that is not part of the request.

## Skill access for one Agent

```bash
weiagent agent skill show AGENT_ID
weiagent agent skill enable AGENT_ID SKILL_NAME
weiagent agent skill disable AGENT_ID SKILL_NAME
weiagent agent skill edit AGENT_ID --file SKILLS_OVERRIDES.json
```

```json
{
  "skills": [
    {"name": "SKILL_NAME", "enabled": true}
  ]
}
```

Each Agent has its own independent Skill enablement list. All user-installed Skills default to disabled for every Agent, including Skills installed after the Agent was created; enable only the ones the Agent needs. `weiagentcli` is not part of this list: it is enabled exactly when the Agent's terminal tool is enabled and cannot be changed through Skill overrides. Skill groups are catalog organization only and do not affect access.

`agent skill show` also wraps per-Agent access in `overrides`. Preserve unrelated entries in that `skills` array; the file command accepts this object or the whole response.

## Run an Agent

```bash
weiagent agent run AGENT_ID "PROMPT"
weiagent agent run AGENT_ID --stream "PROMPT"
weiagent agent run AGENT_ID --conversation CONVERSATION_ID "PROMPT"
weiagent agent run AGENT_ID --thinking-level off "PROMPT"
weiagent agent run AGENT_ID --thinking-level low "PROMPT"
weiagent agent run AGENT_ID --thinking-level medium "PROMPT"
weiagent agent run AGENT_ID --thinking-level high "PROMPT"
weiagent agent run AGENT_ID --thinking-level x-high "PROMPT"
```

If `PROMPT` is omitted, the CLI reads it from stdin. Without `--conversation`, the CLI creates a new conversation for the run; with it, the CLI validates that the conversation belongs to `AGENT_ID` before starting a run. `--stream` follows the run event stream until `done`, `cancelled`, or `error`. A successful request that only starts a run is not proof that the Agent completed its work; consume the stream and inspect the final status.

### Task planning and Plan Mode

When enabled, `task_planning` manages the active plan in the current conversation. Follow the tool schema even for a single step.

- If a tool requires `planning_id` and there is no active plan, call `task_planning` with `action=create`, `explanation` and `plan`. Omit `planning_id`. Set the first step to `in_progress` and all remaining steps to `pending`.
- Use the same six-character `planning_id` from the result for calls that require it while the plan is active. Omit it from tools that do not declare it.
- Update steps in order with `task_planning` using `action=set_status`, `planning_id`, `item` (1-based) and `status`. Completing all steps retires the ID.

The UI's **Plan Mode** is a separate interactive workflow. It exposes `plan_mode_interaction`, requires at least two focused clarification questions, permits inspection without changes, and waits for explicit UI approval before execution. Plan Mode disables `task_planning` for that turn; never mix the two protocols or emit their JSON/XML protocol payloads as ordinary assistant text.

With `--format json`, streamed output is one JSON object per line, such as `delta`, `tool_call`, `tool_result`, `done`, `cancelled`, or `error` events.

### T3 Code delegation

When enabled, use `t3_code_config` to inspect or update the current Agent's T3 project/provider/model, and `t3_code_delegate` for execution. Runtime installation, login, pairing, and starting/stopping T3 are managed in the tool settings UI; there is no top-level `weiagent t3` command.

For Agent tool override JSON, omitted `project_id`, `provider_instance_id`, and `model` inherit global defaults; explicit `null` selects automatically. Switching the provider without a model uses that provider's automatic model selection instead of inheriting another provider's model. A provider and a model may be selected independently. The config tool's empty-string convention removes an override and restores inheritance.

Delegation can start a fresh thread (`thread: "new"`), continue the bound thread (`thread: "continue"`), or bind an exact thread ID. `action: "wait"` and `action: "cancel"` also accept an exact thread ID. Preserve returned thread/project/run IDs. An `interrupt_requested` response acknowledges a request; verify later before claiming cancellation finished. A wait timeout can leave work running; query the thread instead of submitting the task again. Pending approvals and questions must be handled in T3 Code, then followed with `action: "wait"`.

## Verification

After a mutation, run the narrowest matching read command:

```bash
weiagent --format json agent show AGENT_ID
weiagent --format json agent profile show AGENT_ID
weiagent --format json agent mcp show AGENT_ID
weiagent --format json agent skill show AGENT_ID
weiagent --format json agent tools show AGENT_ID
```

Use `agent show AGENT_ID --full` only when several sections changed or the complete aggregate state must be checked.
