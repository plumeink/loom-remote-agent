# 用一个工作台运行和管理 Loom Harness

2026-11-24 产品目标已封板。用户打开官方插件的 `/webui/` 入口，按自身权限与 Agent 对话、管理资源、追查执行结果。Agent、插件和工具管理属于核心交付。其余范围包括模板与模型、Toolset 与连接、Session 与 Run、Goal 与审批、上下文及原文、事件投递与调度、HOME 配置与诊断。

管理界面与聊天操作共享同一份资源和服务端权限。新建 Agent 默认可查看自身配置。所有者在设置中按字段开放自我修改，页面分开展示所有者指令和 Agent 自己维护的指令。兼容已有模板创建的实例，模板名称不授予权限。[Agent 管理目标](../../../spec/goals/agent-management.md) · [操作契约](../../../spec/reference/agent-management.md)

资源详情统一提供「与 Agent 讨论」。用户从当前可对话且具备相应能力的 Agent 中选择，检查草稿后自行发送。打开入口不授予权限、不触发执行。管理其他 Agent 须通过已授权的 OI Service。修改后回到详情核对生效值，从 ToolCall 追溯操作来源。

OI 连接与工作区管理共用一份授权目录。连接页配置接入与授权，工作区页按 Host 管理项目和 App。Agent 设置可用范围与默认项，Session 可分别多选工作区和普通 Service。预览和实际调用使用相同的来源与名称映射。[本轮工作区目标](../../../spec/goals/oi-http-workspaces.md)

2026-11-25 的[网页对照记录](../../../acceptance/webui-comparison.md)覆盖了当时的工具查找、执行过程、Service 授权和输入建议。本轮管理入口的行为按[产品范围与验收](../../../spec/goals/webui.md)核对。
