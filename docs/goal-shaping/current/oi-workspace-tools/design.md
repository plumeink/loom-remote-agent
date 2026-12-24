# OI 接入与工作区管理

**已确认目标，待实现。** 以能实际执行操作的 App 实例为能力来源，去掉独立 Service。设备、项目、实例与操作已有各自的身份。RA 只保存选择，从当前 Run 的有效工具目录生成 Env，无需另建环境对象。[选择与验收](../../../spec/goals/oi-http-workspaces.md#app-selection)

## 从设备接入到直接使用

OI 独立交付。RA 提供手动安装脚本和 Docker Compose，可组合部署 OI 或接入已有 OIS。默认组合由发行程序准备首个可用的 Code Mode 执行器和本机 Workspace Bundle，RA Server 无须托管这些进程。

- 另一台设备只需安装 OIC，指定 OIS 并确认管理范围。独立 OIC 内置 `oic` 管理 App，OIS 核验登记后按批准范围自动发布管理操作。没有 Registry、Shell 或工作区时，获准的 Agent 也能通过它从可信地址安装第一个应用。Registry 按需配在目标机。
- 用户明确要求安装并使用时，展示一次完整计划。已有授权覆盖时自动执行，否则由有权者确认相应差额。OIC 登记就绪的实例。OIS 核对来源与发布范围后按声明自动发布，再按消费身份核权。RA 按批准范围把实际成员纳入指定 Agent 的可用范围，只自动选入发起 Session，不改默认值、其他会话或其他 Agent。仅安装或发现不能代替使用授权。
- Agent 调用内置 `refresh_context({"scopes":["tools"]})` 后，在同一 Run 的下一次模型调用中检索获准的新工具。原调用、审批和委托仍按原目录核对。用 [Windows 安装 Browser 并打开百度](../../../spec/goals/oi-http-workspaces.md#windows-bundle)验证接入、发布、授权、刷新到使用的完整过程。

## 让 Agent 管理 RA

Agent 查看或调整自己的配置使用 RA 内置 `loom.self`。需要管理其他 Agent、会话、运行或插件时，选择获授的 `remote-agent` 实例或相应 Action，沿用统一的权限、默认选择和按需发现机制。只要交办能力时可以单独开放 `call_agent`。

项目工作区继续管理代码与文件。`ra-home` 只为明确按文件维护配置的场景提供受限视图，和 WebUI、管理工具共用同一份修订。默认不把它装配给模型。改自己的配置不依赖工作区、OIS 或 Shell。[接入与验收](../../../spec/goals/agent-management.md)

## 项目与独立 App 实例

管理员在 RA 连接一次 OIS，就能在「工作区管理」看到该连接获准管理的 Host，包括已发布管理入口但还没有项目的 Host。选择环境和 App 创建项目后，项目就能出现在有权限的 Agent 和 Session 的选择器里。一个会话可以同时使用同一台机器上的多个项目，也可以跨机器、跨 OIS 选择独立 App 实例及操作。

Agent 能从当前会话已经选用、已获授权的项目辨认[可核对的环境入口](../../../spec/reference/oi-http-workspaces.md#environment)。即使来信没提供路径，也能自己判断是否值得查、从哪里查。记忆可以影响注意力，不能授予访问权。One 决定这次 Matter 需要核对什么，RA 保证模型见到的入口与实际选择、操作来源能对上。

## 同一个工作区可以共享资料，也可以按身份分配目录

开发项目默认共享目录。办公项目可由管理员选择按 Session、Agent 或用户分配目录。一个会话同时选中两者时，Agent 用项目别名和相对路径即可读代码、写报告，换副本后仍能找到原文件。无需模型填写主体、主机路径或预先建目录。项目按稳定 ID 选择，个人目录不会变成新的工作区或工具集。

RA 从已核验的调用上下文提供身份依据，官方 `workspace` App 管理目录绑定、归档和可选的 WebDAV 访问。取消选择或结束会话保留资料。归档需单独授权、预览和明确确认。RA HOME 继续只用于管理配置。详见[目录使用契约](../../../spec/reference/oi-http-workspaces.md#directory-binding)和[跨会话验收](../../../spec/goals/oi-http-workspaces.md#directory-tests)。

## 已确认的目标分工

- Host 上的官方 `workspace` OIApp 可管理多个项目、请求 OIC 启停项目实例，并将每个项目的能力绑定到实际执行实例、操作和目录范围。OIS 按通用规则核验登记和发布权限。工作区含义由该 App 与 RA 工作区插件约定。项目改名、增减 App、重启和重复连接沿用原身份。
- RA 的 `internal-tools` 同步获授权的 HTTP 目录。管理和执行调用都经内嵌 OIC SDK 与 Core 发往选定的 OIS，分别保留管理请求和 ToolCall。官方工作区插件复用它发现管理和执行入口、汇总状态、提交管理操作、装配所选项目。管理权限单独授予。项目专用成员只随项目提供，不能再经独立 App 入口绕开项目范围。
- 本机和远端使用同一工作区 Bundle。RA 发现符合授权和接入设置的新项目后，将其列为候选。Host 管理、工作区管理与使用项目分别授权。
- Agent 设置允许范围和默认项。Session 创建时复制默认或显式选择，允许空选，后续可独立调整。「按应用」和「按设备」只是同一份选择的两种视图，支持选整个目标或指定 Action。自动发现增加候选项。更改可在当前 Run 主动刷新，未刷新时由下个 Run 装配。撤权立即约束新派发。
- 需要区分目标时用目录给出的 `target` 指定工作区或 App 实例。同名 Action 在不同实例、目录或权限下保留各自入口。文件、终端和 Skill 在 OI 侧绑定实际项目。RA 记录模型可见名、来源、ToolCall 和 OI 调用号，不接管本地进程或文件操作。

[内嵌 SDK 与独立 OIC 的分工](../../../spec/architecture/oi-integration.md) · [本轮目标与跨仓验收](../../../spec/goals/oi-http-workspaces.md) · [管理、装配与迁移规范](../../../spec/reference/oi-http-workspaces.md)

## 已有接入

[升级核对](../../../spec/reference/oi-http-workspaces.md#service-baseline)列出了上线版字段与切换规则。首轮[按 MCP 登记工具集](../../archive/oi-workspace-tools/2026-11-24-service-toolsets/design.md)已归档。目标版本采用显式一次性迁移。不能确认原来源、范围和授权的选择需重新核对，不保留 Service 运行时回退。
