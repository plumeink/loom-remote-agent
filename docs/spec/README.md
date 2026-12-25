# Loom Remote Agent 规范

从[项目目标与职责边界](goals/project.md)开始。Remote Agent 管理 Agent、对话、推理和上下文，保留管理自身状态和上下文的内置工具，外部执行统一经 OI 接入。开发时按[运行架构](architecture/runtime.md)、[双向接入](architecture/oi-integration.md)和各项现行契约核对。

运行实例用 `GET /api/openapi.json` 列出当前身份可用的入口。[部署手册](../../deploy/README.md)说明怎样启动，[跨仓验收](../acceptance/core-oi.md)说明怎样验证，[联验记录](../acceptance/core-oi-results.md)只证明当次所列范围。统一调用身份仍是目标设计，已接入的宿主工具见[当前契约](reference/contracts.md#host-tools)。

| 读者要解决的问题 | 从哪里开始 |
| --- | --- |
| 在 RA 网页拉两个 Agent 进群，谁收件、谁决定是否参与？ | [目标和验收](goals/project.md#agent-chat) · [官方 Chat 插件](reference/chat.md) |
| 多群和私聊交叉时，如何接待、续办和修订判断规则？ | [Matter 路由与自我管理](reference/matter-routing.md) · [无引用验收](reference/chat.md#交流延续与归属) |
| 去掉 Service 后，Agent 和 Session 怎样按应用或设备选择能力？ | [实例选择与验收](goals/oi-http-workspaces.md#app-selection) · [选择器](goals/webui.md#capability-picker) · [领域概念](concepts/domain.md#external-capabilities) · [插件与数据流](architecture/oi-integration.md#instance-catalog) · [选择、Env 和迁移契约](reference/oi-http-workspaces.md#app-selection)。已确认的目标，待实现。 |
| 两台电脑都有同名项目和 Browser，怎样确认操作落在哪一台？ | [环境目录](reference/oi-http-workspaces.md#environment) · [工具名与目标参数](reference/oi-http-workspaces.md#tool-exposure) · [双 Host 交叉验收](goals/oi-http-workspaces.md#environment-targets) |
| 从网页给 Agent 添加一台 Windows 电脑 | [目标](goals/oi-http-workspaces.md#device-join) · [插件边界](architecture/oi-integration.md#device-join) · [接口与权限](reference/oi-http-workspaces.md#device-join) |
| 工具返回后如何带入相关旧经历、核对材料送达，并为答复留出一轮？ | [验收目标](goals/project.md#evidence-tests) · [批次与收尾](architecture/runtime.md#evidence-loop) · [宿主回执协议](reference/contracts.md#host-context) · [无效终答](reference/contracts.md#模型与交付) |
| 关闭按需回忆后，新 Session 还能获得哪些当前认识？ | [投影与压缩](architecture/runtime.md#current-cognition) · [修订和撤回](reference/contracts.md#current-cognition) · [跨 Session 验收](goals/project.md#evidence-tests) |
| 如何核对迟到的反馈和过往经验在选择前后各出现了哪一版？ | [摆锤与 Aurora 对照](goals/project.md#feedback-tests) · [跨会话取证](architecture/runtime.md#feedback) · [模型请求中材料的位置](reference/contracts.md#host-projection) |
| 没有来信时，One 如何在主 Session 私下思考，想联系别人时又如何确认发送结果？ | [职责与接续](architecture/runtime.md#private-reflection) · [输入来源与回执](reference/contracts.md#private-input) · [验收目标](goals/project.md#private-reflection-tests) |
| 同一 Agent 如何试想两个方案，接回结论或独立接续？ | [Matter、Session 与 Branch](concepts/domain.md) · [内置操作目标](reference/contracts.md#context-tools) · [运行与恢复](architecture/runtime.md#context-branch) · [普通 RA 和 One 验收](goals/project.md#branch-tests) |
| 如何用脚本或 Compose 部署、复用独立 OI、准备第一个执行器？ | [发行组合与初始化](architecture/oi-integration.md#deployment) · [部署验收](goals/project.md#deployment-tests) · [内置工具边界](reference/contracts.md#builtin-tools) · [RA HOME 文件视图](reference/home.md#ra-home) |
| 改了系统指令、工具或 Skill，怎样让当前 Run 用到？ | [刷新范围与参数](reference/agent-management.md#refresh-context) · [请求边界与历史追溯](architecture/runtime.md#run-tool-refresh) |
| Agent 如何在新设备装上应用并立即使用？ | [Windows 首次接入到 Browser 打开网页](goals/oi-http-workspaces.md#windows-bundle) · [授权与时序](architecture/oi-integration.md#install-and-use) · [刷新工具](reference/oi-http-workspaces.md#refresh-tools) |
| RA 如何调用 OI，外部应用又怎样交办给 Agent？ | [目标架构与 OIC SDK 分工](architecture/oi-integration.md) · [存储与事务](architecture/oi-integration.md#storage) · [工具回执](architecture/oi-integration.md#outbound) · [Agent 入口收件](architecture/oi-integration.md#inbound) · [跨仓验收](goals/project.md#oi-interop) |
| 如何辨认实际调用者、被代表方与最初发起者？ | [ActorRef 与 InvocationContext 目标契约](architecture/oi-integration.md#actor-identity) · [跨副本与撤权验收](goals/project.md#actor-tests) |
| 谁执行 `code_exec`，组合跨 OIS 工具时由谁审批？怎样让另一个 Session 复用程序？ | [Code Mode 委托与程序发布](architecture/oi-integration.md#code-mode) · [联验](goals/project.md#code-mode-acceptance) |
| 怎样在多个 OIS 上管理工作区、用同一个包运行多个项目？ | [接入设计](../goal-shaping/current/oi-workspace-tools/design.md) · [Windows 工作区](goals/oi-http-workspaces.md#windows-workspace) · [Mac 双项目验收](goals/oi-http-workspaces.md#mac-ws-01) · [远程装包](reference/oi-http-workspaces.md#package-manager) · [工作区管理](reference/oi-http-workspaces.md#management) · [现有部署与迁移](reference/oi-http-workspaces.md#service-baseline) |
| 如何核对上线版的 Service 与项目选择？ | [现行字段与一次性切换](reference/oi-http-workspaces.md#service-baseline) · [现行会话管理](reference/agent-management.md#service-baseline) |
| 同一项目怎样共享文件或按身份分配目录？如何找回成果、归档与交付？ | [目录绑定与 Agent 体验](reference/oi-http-workspaces.md#directory-binding) · [跨会话验收](goals/oi-http-workspaces.md#directory-tests)。目标设计，待联验。 |
| 完整 WebUI 覆盖哪些管理操作？如何核对界面、聊天和真实运行操作的是同一份资源？ | [WebUI 目标与验收](goals/webui.md) · [工作台入口与运行说明](../../README.md#浏览器工作台)。 |
| 工作区 Skill 索引如何刷新、读取与隔离？ | [工作区 Skill](reference/oi-http-workspaces.md#session-skills) · [当前 Run 采用的索引与正文](reference/agent-management.md#refresh-context) |
| 如何编写 Agent spec、添加独立 Tool，或配置同一插件实例的多个连接？ | [HOME 资源规范](reference/home.md)和[配置生效与恢复的验收](goals/v1.md#home-acceptance) |
| Agent 怎样调整自己，怎样通过 OI 管理 RA？什么情况下才编辑 YAML？ | [最小接入与验收](goals/agent-management.md) · [工具、Action 与生效时间](reference/agent-management.md) · [管理数据流](architecture/oi-integration.md#ra-management) · [已有 Agent 与权限边界](reference/agent-management.md#migration) |
| 怎样从官方或第三方 AgentTemplate 创建 Agent，核验实际权限和插件效果？ | [模板、包清单与插件配置](reference/home.md#agent-templates) · [授权与真实调用验收](goals/v1.md#agent-template-acceptance) |
| 受限 Lua 插件、模型提交的程序与 OI 工具怎样分工？ | [Rust 宿主与 Lua 插件](architecture/runtime.md#rust-宿主与-lua-插件) · [工具来源与固定修订](reference/tool-sources.md) |
| Chat 发来的消息会进入哪个 Session？ | [原生接待](reference/matter-routing.md) · [按场合交办与定向投递](architecture/oi-integration.md#inbound) · [One 按原事项接手](architecture/oi-integration.md#one-handoff) · [收件扩展的状态](reference/event-catalog.md#one-inbox) |
| RA 的推理与 App 的单次模型请求怎样分工和核对用量？ | [模型执行路径与逐次核准](architecture/oi-integration.md#model-use) · [跨仓验收目标](goals/project.md#oi-interop) |
| 怎样让模型直接看、听，换模型或副本后如何接手？ | [选模、按需回读与动作边界](architecture/runtime.md#multimodal) · [媒体缺口、喊停与换模联验](goals/project.md#multimodal-tests)（目标，待实现） |
| 工作 Agent 怎样持续观察、操作电脑、等回复并及时遵守改口？ | [Worker Session 与执行池的分工](architecture/runtime.md#continuous-session) · [一起在 MC 盖桥](goals/project.md#continuous-session-tests)（目标，待联验） |
| 一个 Agent 写的观察或操作程序怎样交给另一个使用？ | [程序复用与控制权](architecture/runtime.md#program-reuse) · [首次玩魔兽世界](goals/project.md#program-trial)（目标，待联验） |
| Code Mode 和 computer-use 分处两台电脑时，谁选路径、谁能改口或叫停？ | [委托与持续授权](architecture/oi-integration.md#execution-placement) · [Worker 如何跟进](architecture/runtime.md#continuous-program) · [同机与跨机联验](goals/project.md#placement-trial)（目标，待实现） |
| 怎样验收普通交办、Goal 续跑、图片输入、故障切换及结构化结果？ | [目标与验收](goals/v1.md) |
| 第一期怎样算完成，验收人怎样模拟用户操作 API 并核对真实结果？ | [第一期完成标准](goals/v1.md#phase-one-acceptance)和[API 验收用例与执行说明](../acceptance/README.md) |
| Session、Run、Event 分别属于谁？不同调用怎样关联？ | [领域概念](concepts/domain.md) |
| 宿主发布哪些事件，具体有哪些字段，谁需要监听？授权订阅与 Run 输出分别返回什么 SSE 帧？ | [Remote Agent 事件目录与监听契约](reference/event-catalog.md)区分宿主事件与拟增的订阅接口。 |
| 哪些状态必须能恢复？哪些能力适合做成插件？ | [设计原则](principles/design.md) |
| Run 何时交付、等待或主动续跑？历史压缩后，工具回执如何唤醒原 Run？ | [运行架构与时序](architecture/runtime.md) |
| 怎样在原 Session 定时复查？如何改期、撤销和核对过期提醒？ | [一次性唤醒](reference/contracts.md#wakeups) · [到期 Event](reference/event-catalog.md#wakeup-due) · [离线与重启验收](../../tests/acceptance_wakeup.py) |
| 多个 Pod 共用数据库和 Redis 时，WebUI 怎样切换副本、接续输出和控制同一个 Run？ | [多 Pod 运行边界](architecture/runtime.md#multi-pod) · [跨副本验收](goals/project.md#multi-pod-tests) · [多进程实测](../acceptance/core-oi-results.md#故障恢复与隔离) |
| 一个逻辑入口如何从默认 1 个 worker 扩容？如何比较 1、2、4 个 worker 的表现？ | [入口与可调执行池](architecture/runtime.md#worker-pool)和[单机压测验收](goals/v1.md#worker-pool-acceptance) |
| 默认本地总线如何恢复？Redis 怎么启用？重送同一事件时，两个独立订阅如何各自处理？ | [事件分发与替换总线](architecture/runtime.md#event-distribution)和[分发故障验收](goals/v1.md#event-distribution-acceptance) |
| 首个工具回执丢失后，换 worker 怎样找回原作业？ | [工具恢复能力](reference/contracts.md#外部工具的恢复能力) |
| 大段文本工具结果怎样保存为 Note？如何从 Session 和 Event 取得引用，再搜索正文、分页续读或取精确行区间？ | [Note 的写入、检索与读取](reference/contracts.md#notes)和[日志回读验收](goals/v1.md#notes-acceptance) |
| 聊天应用怎样取得输入框推荐？用户先发了新消息时如何处理？ | [上层调用契约](reference/contracts.md#输入框推荐)、[宿主只读采样](architecture/runtime.md#输入框推荐的只读采样)和[验收场景](goals/v1.md#输入框推荐) |
| 外部应用和插件作者可以依赖哪些契约？接口与事件名确定到什么程度？ | [接口、工具和事件参考](reference/contracts.md) |

## 追溯旧方案

[首轮整体评审](../design-review.md)、[旧 MCP 接入](goals/oi-workspace-tools.md)、[旧 Toolset 示例](reference/oi-workspace-tools.md)和[混合工具集回归](goals/v1.md#mixed-toolset-acceptance)用于复核历史配置。直连 MCP 和本机 Code Mode 执行器只在[历史调试夹具](../acceptance/core-oi.md#区分兼容夹具和交付程序)中启用，不能用于部署。

需要追溯设计取舍时，阅读[当前设计共识](../goal-shaping/current/loom-agent/design.md)。[首轮归档总览](../goal-shaping/archive/loom-agent/2026-11-23-initial/overview.md)保留了首轮接口和运行职责清单。[首轮讨论笔记](../goal-shaping/archive/loom-agent/2026-11-23-initial/notes.md)记录采纳、暂缓和未决事项。后续确认的普通交办结束条件及 Goal 插件职责见[2026-11-24 补充归档](../goal-shaping/archive/loom-agent/2026-11-24-goal-continuation/design.md)。
