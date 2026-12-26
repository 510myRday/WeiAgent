# Skill Operations

Skills are prompt-and-resource packages. The catalog contains metadata; the Agent must load the relevant `SKILL.md` or reference file before relying on its instructions. A Skill is not active merely because it appears in `skill list`.

Use this reference for Skill discovery, loading, installation, reloads, removal, groups, and Agent Skill access.

## Discovery and selective loading

```bash
weiagent --format json skill list
weiagent --format json skill show SKILL_NAME
weiagent --format json skill content SKILL_NAME
weiagent --format json skill content SKILL_NAME --path references/FILE.md
```

`skill list` returns names, versions, groups, and built-in state. `skill show` returns the manifest and file inventories. `skill content` reads `SKILL.md` by default; pass a relative path to load a reference or another bundled file.

Run a Skill through an Agent with:

```bash
weiagent --format json skill run SKILL_NAME "TASK"
weiagent --format json skill run SKILL_NAME --agent AGENT_ID "TASK"
```

If `--agent` is omitted, the CLI selects the built-in Agent. Use an explicit Agent whenever the task depends on a particular model, workspace, or permission set. `skill run` checks that the Skill exists and is enabled for the selected Agent (`weiagentcli` is enabled only when that Agent's terminal tool is enabled), then invokes it as an Agent prompt; it does not install, reload, or edit the Skill.

For AI use, prefer this progressive-disclosure sequence:

1. `skill list` to find a Skill.
2. `skill show SKILL_NAME` to inspect its references.
3. `skill content SKILL_NAME --path references/RELEVANT_FILE.md` to load only the needed detail.

## Install and reload

```bash
weiagent skill install SOURCE
weiagent skill install SOURCE --group-id GROUP_ID
weiagent skill install SOURCE --proxy-id PROXY_ID
weiagent skill reload
```

Installation is service-first: use `weiagent skill install SOURCE` to place the Skill into the current WeiAgent service, then verify it with `skill list` or `skill show`. A downloaded source directory or archive is an input to installation; the workflow is complete after the Skill appears in the service catalog.

`SOURCE` can be a local Skill directory, archive, or supported URL. Local sources must be accessible on the service host; prefer absolute paths because relative source paths resolve in the service process, not the CLI shell. The client does not upload a local directory to a remote service. A valid Skill directory contains a regular `SKILL.md` with `name` and `description` frontmatter. Network imports can use a configured proxy.

Installation is asynchronous. The CLI waits for the import task and prints the final result. Failed or cancelled imports print the final task and exit nonzero. Inspect the source layout and error before retrying with the narrowest supported source path. A timeout can leave the service import running; inspect `skill list` before starting another import. After a successful import, run `skill show` and load the content that will actually be used.

Reload rescans the Skill root and is useful after external files were changed. The built-in `weiagentcli` Skill is materialized by the service at startup and belongs to the protected `builtin` group.

## Remove and per-Agent enablement

```bash
weiagent skill remove SKILL_NAME
```

Skills have no global on/off switch. Each Agent enables the Skills it needs individually; newly installed Skills start disabled for every Agent. Use the commands in `references/agents.md`:

```bash
weiagent agent skill show AGENT_ID
weiagent agent skill enable AGENT_ID SKILL_NAME
weiagent agent skill disable AGENT_ID SKILL_NAME
```

Do not delete or replace the built-in `weiagentcli` Skill. It is materialized from the executable on service startup. `skill reload` rescans the Skill root, but it does not replace the protected built-in content. `weiagentcli` has no independent toggle: it is enabled for an Agent only while that Agent's terminal tool is enabled, and cannot be enabled or disabled with the commands above.

## Skill groups

Imports can include attached Skills. Inspect `source_skill` in `skill list` and verify the main and attached names and group IDs. Attached Skills share the source icon. An import into a group applies that group to eligible attachments while preserving manual moves. Enable each needed Skill on its intended agent and check `agent skill show AGENT_ID` for effective access.

Group IDs are returned by `skill list` in the `groups` section. Groups only organize the Skill catalog in the UI; they do not grant or revoke Agent access. Preserve individual Skill entries when editing the full `skills` document.
