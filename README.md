开发者启动命令
- Windows
`scripts/dev.ps1`
- Linux/Mac
`scripts/dev.sh`

测试与检查命令
- Windows
`scripts/dev-test.ps1`
- Linux/Mac
`scripts/dev-test.sh`

微信渠道
- 在「设置 → 渠道管理」添加微信渠道，选择智能体群聊及已有会话（也可新建），保存后扫码连接。
- 微信普通文本使用现有群聊执行流程，由内置智能体承接；`@成员名 内容` 指定群成员，支持连续 @ 多个成员，同名时使用 `/members` 中的完整成员 ID。
- `/new [名称]` 新建会话，`/sessions` 查看列表，`/switch 名称或完整ID` 切换，`/status` 查看状态，`/stop` 停止当前任务。新建、切换只改变该渠道的绑定。
- `/compress`、`/plan 内容`、`/skill 名称 内容`、`/mcp 名称或ID 内容`、`/tool web_search 内容` 使用网页端相同能力；`/shortcuts` 列出可用项，`/help` 查看帮助。`//` 用于转义以 `/` 开头的普通文本。
- 工具审批会回传到微信；`/approvals` 查看当前会话待审批操作，`/approve ID` 或 `/reject ID` 仅批准或拒绝这一次操作。原有工具权限规则继续生效。
- 当前支持微信 ClawBot 私聊文本、已转文字的语音；其他附件使用网页端发送。WeiAgent 服务需要保持运行。切换会话后，旧任务的异步回复仍会携带来源会话名称。
- 收件与轮询游标一起持久化；发件失败自动退避重试，并可在渠道页手动重试。重启后不会自动重跑已开始的消息，以免重复执行工具；请根据中断提示查看执行结果。
- 同一微信机器人只能绑定一个渠道。断开或删除渠道会清除本地凭据及待收发队列，保留群聊会话记录。

接入协议参考：[腾讯微信插件协议文档](https://github.com/Tencent/openclaw-weixin/blob/main/docs/protocol_zh_CN.md)。
