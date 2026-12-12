# Loom Remote Agent 规范

从[项目目标与职责边界](goals/project.md)开始。Remote Agent 管理 Agent、对话、推理和上下文，保留管理自身状态和上下文的内置工具，外部执行统一经 OI 接入。设计新功能时以该目标为准。首版范围和参考契约也记载了已有实现，供兼容和迁移时查阅。

首次阅读可从[整体设计总览](../design-review.md)入手，沿一项交办查看领域模型、REST、插件、工具、事件与订阅，再对照 HOME 中的目录和 YAML。服务的启动方式见[仓库首页](../../README.md)。运行中的实例通过 `GET /api/openapi.json` 列出当前身份可使用的入口，各项验收的实跑范围见[一期验证记录](../acceptance/results-v1.md)。

| 读者要解决的问题 | 从哪里开始 |
| --- | --- |
| 如何用脚本或 Compose 部署、复用独立 OI、准备第一个执行器？ | [发行组合与初始化](architecture/oi-integration.md#deployment) · [部署验收](goals/project.md#deployment-tests) · [内置工具边界](reference/contracts.md#builtin-tools) · [RA HOME 文件视图](reference/home.md#ra-home) |
| 改了系统指令、工具或 Skill，怎样让当前 Run 用到？ | [刷新范围与参数](reference/agent-management.md#refresh-context) · [请求边界与历史追溯](architecture/runtime.md#run-tool-refresh) |
| Agent 如何在新设备装上应用并立即使用？ | [Windows 首次接入到 Browser 打开网页](goals/oi-http-workspaces.md#windows-bundle) · [授权与时序](architecture/oi-integration.md#install-and-use) · [刷新工具](reference/oi-http-workspaces.md#refresh-tools) |
| RA 如何调用 OI，外部应用又怎样交办给 Agent？ | [目标架构与 OIC SDK 分工](architecture/oi-integration.md) · [存储与事务](architecture/oi-integration.md#storage) · [工具回执](architecture/oi-integration.md#outbound) · [Agent 入口收件](architecture/oi-integration.md#inbound) · [跨仓验收](goals/project.md#oi-interop) |
| 谁执行 `code_exec`，组合跨 OIS 工具时由谁审批？怎样让另一个 Session 复用程序？ | [Code Mode 委托与程序发布](architecture/oi-integration.md#code-mode) · [联验](goals/project.md#code-mode-acceptance) |
| 怎样在多个 OIS 上管理工作区、用同一个包运行多个项目？ | [当前设计](../goal-shaping/current/oi-workspace-tools/design.md) · [Windows 工作区](goals/oi-http-workspaces.md#windows-workspace) · [Mac 双项目验收](goals/oi-http-workspaces.md#mac-ws-01) · [远程装包](reference/oi-http-workspaces.md#package-manager) · [工作区管理](reference/oi-http-workspaces.md#management) · [现有部署与迁移](reference/oi-http-workspaces.md#legacy-selection) |
| Service 如何自动发现和去重？Agent、Session 怎样同时选用多个项目和普通 Service？ | [目录与插件](reference/oi-http-workspaces.md#catalog) · [多选、默认与撤权](reference/oi-http-workspaces.md#selection) · [工具命名、搜索与 Code Mode](reference/oi-http-workspaces.md#tool-exposure) |
| 完整 WebUI 覆盖哪些管理操作？如何核对界面、聊天和真实运行操作的是同一份资源？ | [WebUI 封板目标与验收](goals/webui.md) · [目标归档](../goal-shaping/archive/webui/2026-11-24-product-scope/design.md)。[工作台入口与运行说明](../../README.md#浏览器工作台)。 |
| 旧版 MCP 连接如何通过内部工具插件自动发现 OI Service，再通过 API 或 Agent spec 绑定相应 Toolset？ | [封板目标与验收](goals/oi-workspace-tools.md) · [配置、工具命名与同步](reference/oi-workspace-tools.md) · [目标归档](../goal-shaping/archive/oi-workspace-tools/2026-11-24-service-toolsets/design.md)。[浏览器与双仓联验](../../tests/oi_workspace_e2e.py)。 |
| 如何编写 Agent spec、添加独立 Tool，或配置同一插件实例的多个连接？ | [HOME 资源规范](reference/home.md)和[配置生效与恢复的验收](goals/v1.md#home-acceptance) |
| Agent 怎样调整自己，怎样通过 OI 管理 RA？什么情况下才编辑 YAML？ | [最小接入与验收](goals/agent-management.md) · [工具、Action 与生效时间](reference/agent-management.md) · [管理数据流](architecture/oi-integration.md#ra-management) · [已有 Agent 与权限边界](reference/agent-management.md#migration) |
| 怎样从官方或第三方 AgentTemplate 创建 Agent，核验实际权限和插件效果？ | [模板、包清单与插件配置](reference/home.md#agent-templates) · [授权与真实调用验收](goals/v1.md#agent-template-acceptance) |
| 怎样将一个自定义 Lua 工具和一个 MCP 工具组成同一 Toolset，如何核对实际派发？ | [混合工具集配置](reference/tool-sources.md#mixed-toolset)和[专项验收](goals/v1.md#mixed-toolset-acceptance) |
| 各官方插件的代码、配置和 YAML 分别放在哪个目录？ | [逐包目录树与设置示例](../design-review.md#packages) |
| 怎样验收普通交办、Goal 续跑、图片输入、故障切换及结构化结果？ | [目标与验收](goals/v1.md) |
| 第一期怎样算完成，验收人怎样模拟用户操作 API 并核对真实结果？ | [第一期完成标准](goals/v1.md#phase-one-acceptance)和[API 验收用例与执行说明](../acceptance/README.md) |
| Session、Run、Event 分别属于谁？不同调用怎样关联？ | [领域概念](concepts/domain.md) |
| 宿主发布哪些事件，具体有哪些字段，谁需要监听？授权订阅与 Run 输出分别返回什么 SSE 帧？ | [Remote Agent 事件目录与监听契约](reference/event-catalog.md)覆盖现行写入点及本期接入设计。 |
| 哪些状态必须能恢复？哪些能力适合做成插件？ | [设计原则](principles/design.md) |
| Run 何时交付、等待或主动续跑？历史压缩后，工具回执如何唤醒原 Run？ | [运行架构与时序](architecture/runtime.md) |
| 多个 Pod 共用数据库和 Redis 时，WebUI 怎样切换副本、接续输出和控制同一个 Run？ | [多 Pod 运行边界](architecture/runtime.md#multi-pod) · [跨副本验收](goals/project.md#multi-pod-tests)（本次目标，待实现） |
| 一个逻辑入口如何从默认 1 个 worker 扩容？如何比较 1、2、4 个 worker 的表现？ | [入口与可调执行池](architecture/runtime.md#worker-pool)和[单机压测验收](goals/v1.md#worker-pool-acceptance) |
| 默认本地总线如何恢复？Redis 怎么启用？重送同一事件时，两个独立订阅如何各自处理？ | [事件分发与替换总线](architecture/runtime.md#event-distribution)和[分发故障验收](goals/v1.md#event-distribution-acceptance) |
| 首个工具回执丢失后，换 worker 怎样找回原作业？ | [工具恢复能力](reference/contracts.md#外部工具的恢复能力) |
| 大段文本工具结果怎样保存为 Note？如何从 Session 和 Event 取得引用，再搜索正文、分页续读或取精确行区间？ | [Note 的写入、检索与读取](reference/contracts.md#notes)和[日志回读验收](goals/v1.md#notes-acceptance) |
| 聊天应用怎样取得输入框推荐？用户先发了新消息时如何处理？ | [上层调用契约](reference/contracts.md#输入框推荐)、[宿主只读采样](architecture/runtime.md#输入框推荐的只读采样)和[验收场景](goals/v1.md#输入框推荐) |
| 外部应用和插件作者可以依赖哪些契约？接口与事件名确定到什么程度？ | [接口、工具和事件参考](reference/contracts.md) |

需要追溯设计取舍时，阅读[当前设计共识](../goal-shaping/current/loom-agent/design.md)。[首轮归档总览](../goal-shaping/archive/loom-agent/2026-11-23-initial/overview.md)保留了首轮接口和运行职责清单。[首轮讨论笔记](../goal-shaping/archive/loom-agent/2026-11-23-initial/notes.md)记录采纳、暂缓和未决事项。后续确认的普通交办结束条件及 Goal 插件职责见[2026-11-24 补充归档](../goal-shaping/archive/loom-agent/2026-11-24-goal-continuation/design.md)。
