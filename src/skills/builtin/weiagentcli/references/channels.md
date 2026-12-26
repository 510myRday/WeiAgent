# WeChat and Feishu channels

## Resolve a notification destination

```bash
weiagent --format json channel list
weiagent --format json channel show CHANNEL_ID
```

The CLI exposes operational metadata only. Resolve a unique channel by name and kind (`weixin` or `feishu`). Inspect `enabled`, `connected`, `binding_valid`, `notifications_enabled` and `status`. For result delivery require a valid binding and enabled notifications. If paused, disconnected or invalid, explain what needs attention in Settings → Channels. Account pairing, changing recipients and access management belong in that UI. Keep QR codes, secrets, PINs and pairing codes out of chat and logs.

Each channel binds to one agent or one agent group and a conversation owned by that target. Use `agent_id` or `group_id` to identify the binding. A channel's `conversation_id` is its linked chat, which can differ from a routed Feishu group or topic conversation. The channel UUID is the value for `--notify-channel`. It is independent of the task's executor and execution conversation.

For Feishu check `notification_target` (`owner`, `groups`, `both`). A channel may deliver to several configured chats. If the user specifies a different audience, resolve that discrepancy before enabling delivery. The summary does not list recipient IDs. Delivery preferences do not grant approval authority. WeChat uses its bound destination.

```bash
weiagent --format json task create --title "周报" --executor-group GROUP_ID --cron "0 16 * * 5" --timezone "+08:00" --notify-channel CHANNEL_ID
weiagent --format json task update 3 --notify-channel CHANNEL_ID
weiagent --format json task update 3 --clear-notify-channel
```

These are alternatives. Verify the saved channel in [task details](tasks.md). Channel pending and failed counts are aggregate diagnostics. A completed run alone cannot prove an individual message reached a recipient. Never start a real job just to test delivery.

Successful task notifications send attachments from the final public reply using the same rules as chat. For requested deliverables, save files in the workspace's `attachments` directory and include up to three in the final reply. Use `![chart](attachments/chart.png)`, `[[file:attachments/report.pdf]]`, `[[video:attachments/demo.mp4]]` or `[[voice:attachments/brief.opus]]` outside code blocks. A bare path or a tool result alone does not send a file. Each configured recipient receives the same deliverables.

## Channel chat commands

These are messages a user can send to the bot. Use CLI commands in the terminal. Commands and arguments need a space. English aliases ignore case. Use `//` for literal slash-prefixed text.

| User message | Effect |
| --- | --- |
| `/help` or `/帮助` | Show the available command card. |
| `/memo 买牛奶` or `/备忘 买牛奶` | Save text as an ungrouped [memo](memos.md). The old `/task` and `/任务` aliases do the same. No timer or completion state is created. |
| `/memos 关键词` or `/备忘录 关键词` | List up to 20 recent matching memos. Omit the keyword for recent memos across all groups. |
| `/tasks` or `/任务列表` | Show up to 20 manual and scheduled tasks. Append a [task view](tasks.md) such as `manual_without_runs`, `automatic`, `paused` or `ended`. |
| `/run #3` or `/执行 #3` | Start one manual execution with the saved executor. The invocation uses this channel's notification settings and leaves the saved timer unchanged. |
| `/members` or `/成员` | On a group binding, show the lead and subagents. Start the message with one or more `@Name` or `@UUID` tokens followed by spaces to contact subagents directly. |
| `/sessions`, `/new [name]`, `/switch ID`, `/status`, `/compress` | Inspect or manage the bound conversation. |
| `/plan TEXT`, `/goal TEXT`, `/goal off` | Use planning or goal mode in the current conversation. |
| `/queue`, `/guide TEXT`, `/guide #N`, `/remove #N`, `/stop` | Manage the current chat and queued messages. Queue positions are unrelated to shared task numbers. Use `task cancel SEQ` for a managed task running in another conversation. |
| `/shortcuts`, `/skill`, `/mcp`, `/tool` | Inspect enabled shortcuts. The last three commands are English only. Supply a selector followed by the request, e.g. `/skill weiagentcli 列出手动任务`. |
| `/approvals`, `/approve ID`, `/reject ID` | User review of pending operations within the permitted scope. |

Feishu owner DMs support the full set subject to channel options for sessions, shortcuts and approvals. In an allowed group the owner can use `/help`, `/plan`, `/stop`, `/members` and `/run`. Authorized members with execution permission have the same command subset within their authorized scope. Chat-only members get text conversation and `/help`. Group membership alone grants no access. Use the bound owner's DM for memos, shared task management and approvals.
