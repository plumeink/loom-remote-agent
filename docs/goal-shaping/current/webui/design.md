# Loom Remote Agent 工作台与对话

官方 `/webui/` 默认进入聊天。左上角的加号创建 Agent，Agent 行的加号创建 Session，左下角的齿轮打开管理页。按身份管理 Agent、插件、工具和授权，核对模型、投递、审批、运行上下文及原文。管理操作和聊天使用同一份资源。

管理界面与聊天操作共享同一份资源和服务端权限。新建 Agent 默认可查看自身配置。所有者在设置中按字段开放自我修改，页面分开展示所有者指令和 Agent 自己维护的指令。已有实例保留显式授权，模板名称不授予权限。[Agent 管理目标](../../../spec/goals/agent-management.md) · [操作契约](../../../spec/reference/agent-management.md)

资源详情统一提供「与 Agent 讨论」。用户从当前可对话且具备相应能力的 Agent 中选择，检查草稿后自行发送。打开入口不授予权限、不触发执行。管理其他 Agent 须通过已授权的 OI Service。修改后回到详情核对生效值，从 ToolCall 追溯操作来源。

OI 连接与工作区管理共用一份授权目录。连接页配置接入与授权，工作区页按 Host 管理项目和 App。Agent 设置可用范围与默认项，Session 可分别多选工作区和普通 Service。预览和实际调用使用相同的来源与名称映射。[本轮工作区目标](../../../spec/goals/oi-http-workspaces.md)

[交互和验收](../../../spec/goals/webui.md) · [使用说明](../../../../README.md#浏览器工作台) · [入口与跨副本恢复](../../../spec/architecture/runtime.md#multi-pod)
