# loom-harness 设计共识

Loom Remote Agent 的整体目标是管理 Agent 与上下文。宿主管理 Agent、Session、Run、事件和每轮模型输入，保留工具检索与刷新、历史、Note、Goal 等自身能力。操作受控端所需的工具统一通过 OI 接入与执行，具体执行环境归 OI 管理。下文“第一期交付目标”及后续章节保留首版设计，涉及工具来源、执行和通信时以统一接入目标为准。[长期目标与现有实现差距](../../../spec/goals/project.md)

后续开发以[项目规范](../../../spec/README.md)为入口。[首轮设计归档](../../archive/loom-agent/2026-11-23-initial/overview.md)保存了 2026-11-23 的方案和时序图，2026-11-24 的[普通交办与 Goal 续跑设计](../../archive/loom-agent/2026-11-24-goal-continuation/design.md)补充了交付前的判断。

## 统一接入目标

RA 内嵌 Loom Core 管理通用事件与插件机制，自身保留运行状态、模型与上下文、投递和扩展点的定义。旧 HOME 中的事件、订阅进度、在途工具和既有 Lua 插件需能接续。未接入 OIS 时仍能进行纯文本对话。

单机部署继续使用原 HOME 中的 SQLite。RA 管理业务表，Core 管理自己的内部表和迁移，双方在 RA 开启的同一笔事务中保存业务状态与投递记录。进程重启或接手时，沿同一部署的[存储与事务边界](../../../spec/architecture/oi-integration.md#storage)接续。

本次还要支持[多 Pod 部署](../../../spec/architecture/runtime.md#multi-pod)。同一套 RA 的多个 Pod 共用 PostgreSQL 和 Redis。用户通过同一个站点访问 WebUI，请求落到任一健康的 WebUI 副本都能延续登录、对话、运行进度与管理操作，无需固定到某个 Pod。更换或增加副本不会改变已生效的配置。[跨副本验收](../../../spec/goals/project.md#multi-pod-tests)

RA 发行程序可用脚本或 Compose 部署 RA 与 OI，也可复用独立 OI。RA 提供获准的 HOME 文件视图，分布式环境由各副本共用 PostgreSQL 中的资源和修订。Agent 经 OIS 编辑这些文件与 WebUI 使用相同的校验。自动装包、发布和使用的范围见[设备接入共识](../oi-workspace-tools/design.md)。

RA 内嵌官方 OIC SDK，复用本进程 Core 实现 OIS 标准协议。它既可使用 Service，也可按授权把自己的能力登记为 App。独立 OIC 负责托管本机应用。两者共用 Service 的固定来源和授权规则，无需按产品或通信方式区分成员。

工具回执只推进原 ToolCall。外部应用调用获准的 Agent 入口时，RA 对同一次决定只可靠收件一次，再按自己的规则选择 Session、决定是否推理。收件成功与 Run 完成分别核验。[双向架构](../../../spec/architecture/oi-integration.md) · [目标验收](../../../spec/goals/project.md#oi-interop)

模型可以用 `code_exec` 临时组合本轮工具，也可在获授管理权限后保存、测试和发布可复用程序。官方 `code-mode` OIApp 执行受限 Lua、管理代码修订及程序实例的 Action。OIS 另行决定 Service 发布和授权。RA 只保留工具目录、调用与上下文，按原 Run 处理受限委托和审批。保存程序不会保存会话权限。[Code Mode 委托与恢复](../../../spec/architecture/oi-integration.md#code-mode)

## 第一期交付目标

普通用户能通过 API 从模板创建 Agent，在一个 Session 中交办工作、领取基于真实工具结果的答复，断线重连后继续追问。例如查询 T42 得到错误码，稍后问“在哪一行”，新的 Run 能沿原报告读到第 280 行，CI 查询总计一次。管理员和创造者在各自授权范围内配置与扩展同一服务。长任务、回执丢失和更换 worker 时，用户仍可追踪原交办及其结果。

第一期按用户视角验收。由 Codex 操作可运行测试实例的 HTTP API，用实际请求与响应、关联的运行记录和外部接收方记录验证已确认场景。各用例保留自己的实测结论，失败或受阻时能查明停在哪一步。普通模板省略模型时采用部署默认值。等待用户澄清时保存问题和 Run 的关联，普通 Run 的总轮数上限在受理时固定。[第一期验收标准](../../../spec/goals/v1.md#phase-one-acceptance) · [本轮讨论归档](../../archive/loom-agent/2026-11-24-api-acceptance/design.md)

## Agent

Agent 是 harness 中承担工作的主体。Agent 定义包含必要的 system prompt，作为调用模型时使用的内置指令。Agent 也需要一段可供了解其职责的简介，简介的格式和填写要求留待确定。

### 从模板创建 Agent

首版提供普通模板 `standard` 和创造者模板 `creator`，第三方插件也可以提供 AgentTemplate。每个不可变包版本在 `plugin.yaml` 的 `agent_templates` 中列出 `templates/agents/*.yaml`。`AgentTemplate.spec` 复用 Agent 定义字段。调用方可查看可用模板的 ID、简介、来源和包版本，再选定版本、指定新 Agent ID，生成一份独立的 `agent.yaml`。已有 Agent 保留自己的配置，后续创建可选择新模板版本。[模板清单与示例](../../../spec/reference/home.md#agent-templates)

普通 Agent 可以查询自身定义、当前 Session 的历史、直接投给自身 Agent Inbox 的事实，并在当前 Session 写入、检索、读取 Note。两条查询分别按实际会话及收件目标取数，宿主从调用上下文确定当前身份。创造者额外具备开发和管理能力，可查生效版本和随包文档，编写、安装、在获准范围启停插件，修改自身绑定和获准的实例配置，并预览上下文。验证新工具时，应从下一轮实际目录调用，沿 ToolCall 核实执行版本和结果。工具集绑定说明角色可用的操作，每次管理或派发仍受调用者的实际授权约束。

模板示例中，普通 Agent 绑定 `loom.daily`，创造者再绑定 `plugins.authoring` 和 `loom.self_management`。这些工具集名及管理工具名可随接口定版，角色能力和授权边界按上述行为验收。

消费配置的插件包独立声明 `agent_config_schema`，其他提供方的模板也可预填相应字段。创建时按目标插件实例校验 `spec.extensions.<instance-id>`，宿主调用该实例时，只将当前 Agent 对应修订的那份数据传入其 `ctx.agent_config`。实例 Settings 继续由实例管理。同包的其他实例、同一实例处理的其他 Agent 各有自己的配置范围。

### Tool 与工具接入

Agent 可调用的操作统一称为 Tool。harness 支持内置工具。Lua 插件可直接提供工具，也可接入其他来源。例如 MCP 插件负责远程连接与协议交互，将发现的操作登记为 Tool。部署者还可以在实例 HOME 中用 YAML 和 Lua 单独定义工具，由工具管理插件登记。Agent 按稳定 ID 绑定这些工具，各来源使用相同的注册和调用契约。

本期工具来源接入覆盖 MCP 与自定义 Lua 工具，Skill 接入暂缓。MCP 插件在相同的远端授权范围内完整发现工具后，按连接一次更新目录。HOME 工具的定义与脚本一起形成修订。包内工具由包入口登记。三类来源的 ToolCall 都固定本次执行者与版本，派发时复核当前授权，回执按原调用接回。[工具来源设计归档](../../archive/loom-agent/2026-11-24-tool-sources/design.md)

部署者可以在工具管理实例中维护显式成员表，组合来自不同来源的工具。Agent 可绑定整组或单项。宿主按稳定 ID 去重，并按本轮授权、来源状态与绑定开启状态生成目录。初次应用时，明确不存在的成员使该修订无法生效，待发现的远端引用保留为待解析。生效后某个来源失联，集合保留该引用，其他获准成员仍可使用。撤下集合只撤其绑定与共用说明。[混合工具集规则](../../../spec/reference/tool-sources.md#mixed-toolset)

模型本轮可用的业务工具均可通过 Code Mode 调用。显式标记 `direct` 的工具还会列入原生工具列表。所有来源的工具采用同一规则。Code Mode 自身需要一个模型能直接调用的入口。工具集的登记形式、字段名和模型脚本语言见[工具层方案草稿](../../archive/loom-agent/2026-11-23-initial/tools.md)，细节待评审。

### Skill

Skill 留作后续接入需求。已有方向是由插件从本地 `SKILL.md` 读取名称和简介，通过 section 供模型发现，并可提供按需读取正文的工具。Agent 如何关联可用技能仍待细化，官方 `read_skill` 继续暂缓。

### System prompt section

Section 是插件贡献给 system prompt 的一段内容，有注册、刷新和撤出三个操作。Tool 和工具集注册时都可以附带 section。Session 发起时，由 system prompt 插件把 Agent 基础指令和对该 Session 生效的 section 组装成初始 system prompt。此后每次模型调用前检查相关变更，已撤出的片段从后续请求移除。Session 内手动切换工具集留待以后。

## 云端运行需要覆盖的场景

1. 用户发起一次交办，Agent 可以经过多轮模型调用和工具调用，最终交付结果。
2. Agent 并行调用多个工具，各工具可以在不同时间、以不同顺序返回结果。
3. 异步工具可以先开始执行，稍后再把执行结果交回。

Agent 配置、模型每轮看到的消息列表（message list）和 LLM loop 需要一起设计。这些场景应由同一套可扩展、稳定的运行机制承载。

### 每轮模型输入可定制

message list 是一次模型调用的输入。外部可以在从 Event 组装输入时选择材料、排序、编辑、分叉或复制。需要独立延续的历史可由官方 branch 插件创建新 Session。外部编辑的保存协议仍待细化。

loom-harness 提供可组合的上下文与 Agent 管理能力。外部应用决定从工作区的哪些位置发现指令、哪些路径适用，再经 Event 投递材料，或由获准插件贡献 section。宿主按作用域、权限和本轮输入版本完成组装。工作区文件的发现规则由接入方管理。跨 Session 记忆和独立的 outcome 验收插件本期暂缓。

本期提供官方上下文压缩插件。模型输入可以采用已选历史的压缩产物，原始事件保留，见[压缩方案](../../archive/loom-agent/2026-11-23-initial/design.md#context-compaction)。

官方会话分支插件名为 `branch`。它从指定历史位置创建一个可以独立继续的子 Session。见[会话分支设计](../../archive/loom-agent/2026-11-23-initial/design.md#session-branch)。

### Note 与大段文本

Agent 可用 `write_note(description, body)` 在当前 Session 新建 Markdown Note，保存于实例 HOME。超出存储阈值的工具文本由宿主自动保存为 Note，原回执保留预览和稳定的 `note_ref`。Session 历史和结果 Event 可以引用同一份正文版本，换 worker 后仍可按原引用回读。图片及二进制附件继续按原有附件契约处理。

`search_notes(keyword?, cursor?, limit?)` 按描述查找当前 Session 可见的 Note，只返回元数据。取得 `note_ref` 后，模型可用 `read_note` 按页阅读，或用 `grep` 在正文查找字面文本并取得命中附近的原文。普通页默认最多 100 行，搜索页默认最多 10 处命中，两者的正文预算均至多 8 KiB。游标可在同一长行中接着读或搜。显式全文或指定结束行的精确读取受宿主预算约束，超限时返回正文大小和总行数。行号从正文第 1 行起算。读取沿用原引用。[写入、检索与读取契约](../../../spec/reference/contracts.md#notes)

### Rust 核心与 Lua 插件

harness 的主要运行逻辑由 Rust 实现。核心定义扩展点，并通过 `PluginProvider` 加载插件和调用插件登记的处理函数。扩展点的输入、结果和错误由宿主定义。本期仅交付 `LuaPluginProvider`，在 Rust worker 进程内执行 Lua。Lua 值和解释器状态的转换由这个实现负责。后续可在同一接口下接入其他插件载体。

第三方开发者可以编写 Lua 脚本，在 harness 公开的多个扩展点参与运行。扩展范围涵盖上下文组装、模型调用等步骤，也允许为模型调用本身提供实现。harness 随附可直接使用的默认实现。各扩展点的名称、调用契约和具体清单仍待细化。

所有插件都可以通过统一入口声明订阅、消费获准可见的事件，官方与第三方插件使用同一机制。推理触发与上下文组装也支持事件驱动。两者之间保留本次推理的依赖顺序。插件订阅接口、阶段事件与其他能力的复用方式见[统一插件事件入口草案](../../archive/loom-agent/2026-11-23-initial/design.md#plugin-events)。

### 对外 REST API 与插件服务

外部动作需要启动、改变或停止 Agent 的工作时，优先通过 Event 上报与定向投递表达。给已有 Run 补充输入、请求取消统一投给所属 Session，并关联原 `run_id`。这两项只提供事件入口。宿主核验目标与操作权限，按实际消费结果更新运行状态。查询以及 Agent、插件、MCP、Settings 的资源管理沿用 REST；配置变更生效后由运行侧消费相应事件。

外部客户端可以通过 REST 风格的 API 定义和管理 Agent、MCP 接入配置和插件。每个插件都可以选择为自己管理的资源提供对外服务。一个 harness 实例实际提供的 API 随启用的插件而变化。例如，启用任务插件后，客户端可以在同一 harness 服务下创建和查询任务。MCP 接入配置的资源语义由 MCP 插件定义。具体路径、服务的挂载方式和发现接口留待细化。

### 输入框推荐

客户端可在 Agent 答复送达后向插件请求一条下一句建议。插件只读采样调用者获准查看的当前会话版本，结果可以为空。推荐过期或权限已撤回时不展示。采用建议只填入输入框，用户发送时才产生一次真实投递。[设计与调用示例](../../archive/loom-agent/2026-11-23-initial/design.md#composer-suggestions)

### 投递安排

在实际投递与目标 Inbox 之前，harness 提供独立的一层，统一支持直接、定时和条件投递，并允许插件扩展。用户通过 REST API 管理配置，也可以授权 Agent 通过这一层的工具管理同一份配置。接入新的数据源后，可以选择该来源，将事件直接投递或按条件投递。Webhook 是后续接入的例子。用户可以编写脚本，自定义投递条件及命中后如何投递。通过 API 或 Agent 工具管理的都是该安排上的同一份规则。资源名称、字段与各类投递的组合方式见[投递安排草案](../../archive/loom-agent/2026-11-23-initial/overview.md#message-ingress)。

### 本期运行能力范围

本期支持把用户附件（包括图片）交给模型，以及按调用方约定的结构交付并校验最终结果。本期支持选择模型和按配置进行故障切换。专门的子 Agent 委派、父子 Run 调度，以及工作环境和文件检查点恢复暂缓。Session 管理与会话上下文分支保留各自已有的职责。

### 统一 Settings

harness 提供统一的 settings 注册与管理机制。插件包声明配置项，实例保存自己的设置。宿主通过 `/api/settings/{plugin}` 管理对应实例的配置，构建调用上下文时将该次生效的配置值提供给 `ctx`。调用重试或异步接续时沿用原调用固定的设置版本。

### 实例 HOME 与资源生效

每个 loom-harness 实例有自己的 `LOOM_HOME`。包作者维护带版本的插件实现，部署者在独立实例目录选定包版本、配置 settings 和具名资源。一个 MCP 实例可以有多条独立连接。Agent、独立工具、投递安排各自维护 YAML 定义及引用的脚本。Run 等待、Goal 进度和调用回执由宿主持久保存，大型产物按授权引用读取。[目录与资源归属](../../../spec/reference/home.md)

YAML 文件和 JSON REST 读写同一份资源。宿主按期望修订核对并发修改，校验定义、引用、脚本和权限，成功应用后才切换生效修订。失败时保留原生效版本并提供诊断。可以从 ToolCall 查到实际执行的修订，换 worker 后沿原调用接续。具体分包、示例键名和部署用的存储后端保留选择空间。[原讨论补充](../../archive/loom-agent/2026-11-23-initial/design.md#instance-home)

## 云端执行的暂定方向

一次交办对应一个 Run，归属一个 Session。交办给出要完成的工作，以及在什么条件下需要向谁交付什么。用户当面提问，默认应向发问处答复；后台检查约定“只在失败时通知”，检查成功并保存结果即可完成。把报告作为资料投给一个分支时，该分支只收材料，可以始终没有 Run。

逻辑事件总线承载外部输入与内部运行事实。事件送达后，按目标和关联找到相应的材料、调用或交办。worker 接手已有 Run 时，读取它的当前状态和已到的相关事实，同一 Run 按顺序提交决定。可以一次处理同一等待的多份回执，也可以直接派发已获准的动作、继续等待或完成交付。只有需要模型判断时，才由触发策略申请推理，输入策略据此组装该轮 message list。两项策略都走插件机制。[推理触发与输入组装](../../archive/loom-agent/2026-11-23-initial/design.md#model-event-policies)

单机默认以 SQLite 发件箱作为本地事件总线，可在同一 HOME 启动一个服务或多个 worker。需要 Redis Streams 的部署可通过环境变量选用。宿主将业务事实与待发布记录一起持久提交，按稳定的 `event_id` 分发。独立订阅各自记录处理进度，在业务处理结果持久提交后才确认消息。重复送达时，各订阅依自己的处理记录接续。部署可替换总线实现，插件沿用同一套事件订阅接口。对外托管通用订阅的范围仍待定。[事件分发与恢复](../../../spec/architecture/runtime.md#event-distribution)

客户端通过一个逻辑 API 交办和查询工作。默认启动一个 `loom-harness` 进程，同时承担 API 和执行职责，执行池有一个 worker。部署时可调整 worker 数量，也可用同一程序分开运行 API 与执行职责。worker 领取已就绪的 Run 步骤，同一订阅的多个 worker 竞争处理该订阅的事件。不同 Run 的就绪步骤可并行，同一 Run 按状态版本提交推进决定。长等待释放执行名额，条件满足后由可用 worker 接手。[执行池与部署](../../../spec/architecture/runtime.md#worker-pool)

等待工具、定时复查或用户批准时，Run 保留正在等的对象和接下来获准做的动作。真实回执或授权决定通过事件接回原调用，重启后仍可接续同一交办。异步工具按它承诺的结果判定完成，Run 则按交办的交付约定判断何时结束。需要通知时，由答复交付器跟进已准备好的结果，一次交付重试沿用原答复。

换 worker 时，若外部服务可能已创建作业、首个受理回执却丢失，宿主按原 ToolCall 核实。只有外部服务保证同一有效键与原参数仍对应同一作业时才可重交。查询和安全重交均不可行时保留“结果待核实”，Goal 沿用此状态。[首个受理回执丢失的恢复与验收](../../archive/loom-agent/2026-11-23-initial/tools.md#lost-acceptance-receipt)

运行流程和一次版本验收的完整调用时序见[设计草稿中的两张图](../../archive/loom-agent/2026-11-23-initial/design.md#run-diagrams)。

### 普通交办与 Goal 续跑

普通交办中，模型正常给出最终答复、本轮没有请求工具，且交办所需的结果都已就绪时，宿主按原约定校验和交付。用户只要测试作业号，交付作业号即可。用户要最终报告，普通 Run 就按已登记的作业等待，收到报告后继续。

首版提供可选的官方 Goal 插件。调用方在发起交办时显式选用，把目标和完成条件交给同一个 Run。模型准备交付时，如果目标仍有可推进的工作，插件可请求在原 Run 再推理一轮。遇到必须等待的结果，宿主保存等待，收到回执后再推进。模型依据实际产物、测试等证据显式标记目标完成，宿主按交付约定收尾。取消生效或约定的预算耗尽时，宿主停止续跑并记录原因。跨多个独立 Run 的目标留待出现相应用例时再评估。

宿主用原 Run 的内部推理请求 Event 记录续跑决定。为活跃 Goal 工作的每次主模型调用都带上本轮有效的目标和完成条件，即使历史已经压缩。只有 Goal 主动续跑才追加角色为 `user`、来源为 `goal` 的内部说明，随该次 ModelCall 留档。工具回执唤醒原 Run 时，模型按原目标和刚返回的证据判断下一步。摘要完成只恢复对应的输入构建，压缩期间已生效的用户修改和取消仍由原 Run 处理。见[运行规范](../../../spec/architecture/runtime.md#活跃-goal-与上下文压缩)。

## 为什么需要 loom-harness

受控机器可以与 Agent 分开部署。loom-harness 承担模型调用、工具操作与工作接续中的共性复杂度，支持工作持续推进。具体哪些工作可以自主完成、何时需要参与者介入，留待结合“黑灯工厂”等实际场景确定。

## 后续对接背景

项目起点是构建 Loom 原生 Agent。群聊协作和 Agent 对接 Actor 留作后续对接参考。通过 OI 调用能力遵循上文的统一接入目标。
