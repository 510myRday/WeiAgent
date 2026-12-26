# Memos and label groups

Use **Tasks → Memos** (任务 → 备忘录) for text the user wants to keep. Notes, references, shopping lists and ordinary to-dos share this collection. Old notes and both open and completed to-dos were imported into Ungrouped. There is no completion flag, executor, reminder or schedule. For “明早九点让周报组整理并发到飞书”, follow [scheduled tasks](tasks.md). For “记下明天要买牛奶”, save a memo without scheduling anything.

## Find the right group or memo

```bash
weiagent --no-start --format json memo group list
weiagent --no-start --format json memo list --search "发票" --limit 24 --offset 0
weiagent --no-start --format json memo list --ungrouped
weiagent --no-start --format json memo list --group GROUP_ID --search "合同"
weiagent --no-start --format json memo show MEMO_ID
```

The legacy CLI name `note` is an alias of `memo`. Use a memo UUID for the record and a **memo group** UUID from `memo group list` for its label. Agent groups, Skill groups and task sequence numbers are separate. The catalog returns `groups` with `id`, `name` and `count`, plus the `ungrouped` count. A memo can have one group. Omit both filters to search across groups. The list searches the full title and body and returns a 400-character preview. Read the full record before editing. Use offset for pagination and limit 1–100. Clarify ambiguous matches.

## Create a group or a memo

```bash
weiagent --no-start --format json memo group create --name "项目资料"
weiagent --no-start --format json memo create --file MEMO.json
```

These are independent actions. For “在项目资料里记下合同链接”, first look up the group by name. Use an existing match. Create the named group if needed and intended, then use its returned UUID in a temporary JSON file.

```json
{"title":"合同链接","content":"项目合同及签署说明","group_id":"GROUP_ID"}
```

Use the user's actual material. Omit `group_id` or use JSON null to save in 未分组 when no group is specified. Do not create a group named 未分组. Supply a title or body, or both. A group name takes 1–60 characters. Memo titles and bodies have no separate character limits. Keep multiline text intact.

## Edit, move or delete

```bash
weiagent --no-start --format json memo edit MEMO_ID --version 2 --file MEMO.json
weiagent --no-start --format json memo move MEMO_ID --version 2 --group GROUP_ID
weiagent --no-start --format json memo move MEMO_ID --version 2 --ungrouped
weiagent --no-start --format json memo group rename GROUP_ID --name "归档资料"
weiagent --no-start --format json memo group delete GROUP_ID
weiagent --no-start --format json memo delete MEMO_ID --version 2
```

Use only the requested operation. Replace the example version with the current value from `memo show`. Edit replaces both title and content. Keep unchanged text, including a blank title. An omitted group preserves membership on edit. Explicit null moves to Ungrouped. A group deletion moves all its memos to Ungrouped and increments their versions. Deleting one memo removes the record. Only delete on explicit request. If asked to mark an item complete, explain that memos have no status. Do not infer deletion.

After a write, verify the new content and group with `memo show` or check the catalog after a group change. On conflict re-read before retrying. Report the saved memo and group without exposing unrelated private material.
