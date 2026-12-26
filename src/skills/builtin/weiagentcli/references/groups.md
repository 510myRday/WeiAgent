# Agent groups (智能体群聊)

Use a group for ongoing coordination by one lead agent and one or more subagents. A group is a chat executor with its own UUID. A Skill group only organizes the Skill catalog. A Feishu chat is an external communication destination.

## Create

1. Run `weiagent --format json agent list` and `weiagent --format json group list`. Resolve names to UUIDs. If a requested specialist is missing, follow [agent creation](agents.md) when the user wants it created. Verify the agent before adding it.
2. Use the user's choice of lead. If the lead is unspecified, ask who should coordinate. The built-in agent may lead, participate as a subagent or be left out entirely. Never add it automatically. Choose the other members separately.
3. Supply a name of 1–80 characters, exactly one coordinator and at least one distinct existing subagent. Repeat `--member` or pass comma-separated UUIDs. There is no fixed subagent count limit. Never include the coordinator among the members.

```bash
weiagent --format json group create --name "周报小组" --coordinator LEAD_ID --member RESEARCH_ID --member WRITER_ID
weiagent --format json group show GROUP_ID
weiagent --format json group conversations GROUP_ID
```

Verify `coordinator_agent_id` and `member_ids` by ID. Count only distinct subagents in `member_ids`, plus one for total participants. A new group may have no conversations. A task using `--executor-group GROUP_ID` can start a fresh one.

## Edit and route

`group edit` replaces the name and entire roster. First read `group show`. Preserve the existing name and all unaffected members. When promoting a member, remove it from the subagent list. Include the former lead only if it should remain in the group.

```bash
weiagent --format json group edit GROUP_ID --name "周报小组" --coordinator WRITER_ID --member RESEARCH_ID
weiagent --format json group show GROUP_ID
```

The lead handles ordinary group messages and coordinates delegated work. Future turns in existing group conversations use the new lead. Historical message authors are retained. A private conversation with the lead is separate from a group conversation. Use `agent conversations AGENT_ID` for private chats. When using [task bindings](tasks.md), pass the group UUID for group work, even if the conversation record also contains the lead's `agent_id`.

In a channel bound to the group, `/members` shows the lead and mentionable subagents. Leading `@Name message` or `@UUID message` targets a subagent directly. See [channels](channels.md). For asynchronous group jobs, inspect the managed task run rather than assuming the first lead response finishes the job.
