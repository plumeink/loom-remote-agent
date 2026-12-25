# Loom Remote Agent 设计共识

Loom Remote Agent（RA）管理 Agent、Session、Run、投递和每轮模型输入。它保留管理自身资源与上下文的工具，经 OI 使用外部能力。具体设备、工作区、第三方服务和模型提交的程序由 OI 侧执行。`loom-harness` 是宿主程序名。[项目职责边界](../../../spec/goals/project.md)

[项目规范](../../../spec/README.md)区分目标、实现和待联验内容。[首轮归档](../../archive/loom-agent/2026-11-23-initial/overview.md)仅用于追溯早期方案。

## 统一接入目标

RA 内嵌 Loom Core 管理通用事件与插件机制，自身保留运行状态、模型与上下文、投递和扩展点的定义。旧 HOME 中的事件、订阅进度、在途工具和既有 Lua 插件需能接续。未接入 OIS 时仍能进行纯文本对话。

跨部署需要辨认行为主体时，RA 采用 Core 的 [ActorRef 与调用上下文](../../../spec/architecture/oi-integration.md#actor-identity)。RA 为实际行动的 Agent 提供稳定身份，保留外部委托与发起来源的区别。多个 Agent 可以获准代表同一身份发言，各自的管理权限和私有 Session 仍然隔离。模型无需填写身份字段。

单机部署继续使用原 HOME 中的 SQLite。RA 管理业务表，Core 管理自己的内部表和迁移，双方在 RA 开启的同一笔事务中保存业务状态与投递记录。进程重启或接手时，沿同一部署的[存储与事务边界](../../../spec/architecture/oi-integration.md#storage)接续。

支持[多 Pod 部署](../../../spec/architecture/runtime.md#multi-pod)。同一套 RA 的多个 Pod 共用 PostgreSQL 和 Redis。用户通过同一个站点访问 WebUI，请求落到任一健康的 WebUI 副本都能延续登录、对话、运行进度与管理操作，无需固定到某个 Pod。更换或增加副本不会改变已生效的配置。[跨副本验收](../../../spec/goals/project.md#multi-pod-tests)

RA 发行程序可用脚本或 Compose 部署 RA 与 OI，也可复用独立 OI。RA 提供获准的 HOME 文件视图，分布式环境由各副本共用 PostgreSQL 中的资源和修订。仅在明确按文件维护 Agent 定义时开放 `ra-home`，与 WebUI 使用相同的校验。自动装包、发布和使用的范围见[设备接入共识](../oi-workspace-tools/design.md)。

RA 内嵌官方 OIC SDK，复用本进程 Core 实现 OIS 标准协议。它既可调用其他 App 实例，也可按授权把自己的能力登记为 App。独立 OIC 负责托管本机应用。两者共用实例的固定来源和授权规则，无需按产品或通信方式区分成员。

工具回执只推进原 ToolCall。外部应用调用获准的 Agent 入口时，RA 对同一次决定只可靠收件一次，再按自己的规则选择 Session、决定是否推理。收件成功与 Run 完成分别核验。[双向架构](../../../spec/architecture/oi-integration.md) · [目标验收](../../../spec/goals/project.md#oi-interop)

模型可以用 `code_exec` 临时组合本轮工具，也可在获授管理权限后保存、测试和发布可复用程序。官方 `code-mode` OIApp 执行受限 Lua、管理代码修订及程序实例的 Action。OIS 核实实例登记后按声明自动发布，消费权限另行核验。RA 只保留工具目录、调用与上下文，按原 Run 处理受限委托和审批。保存程序不会保存会话权限。[Code Mode 委托与恢复](../../../spec/architecture/oi-integration.md#code-mode)

## 第一期交付目标

普通用户能通过 API 从模板创建 Agent，在一个 Session 中交办工作、领取基于真实工具结果的答复，断线重连后继续追问。例如查询 T42 得到错误码，稍后问“在哪一行”，新的 Run 能沿原报告读到第 280 行，CI 查询总计一次。用户和获授权的 Agent 可以维护同一服务。长任务、回执丢失和更换 worker 时，用户仍可追踪原交办及其结果。

验收按使用者视角核对 HTTP 请求、响应、运行记录和外部接收方记录。模板省略模型时采用部署默认值。等待用户澄清时保存问题和 Run 的关联。普通 Run 默认不限轮数，显式设置时在受理时固定上限，最后一轮汇报进展与受阻原因。[运行验收](../../../spec/goals/v1.md#phase-one-acceptance) · [部署与接入验收](../../../spec/goals/project.md#deployment-tests)

## Agent

每个 Agent 有独立的定义、配置修订和会话。所有 Agent 采用同一种运行机制。模板提供初始配置，权限来自实际授予的操作、资源与字段。新建时提供 `standard`，保留第三方插件的版本化 AgentTemplate。按来源与版本创建后，后续模板更新不影响已有 Agent。[模板清单与示例](../../../spec/reference/home.md#agent-templates)

### 自己的配置与 RA 管理

- **查看和调整自己。** RA 内置 `loom.self`，运行上下文确定当前 Agent。默认可自查，所有者按字段授权修改。所有者指令与自写指令分别保存，Agent 只维护后者。它可以在获准范围内调整工具绑定和默认选择，预览、查历史、恢复修订。指令可显式[刷新到当前 Run](../../../spec/reference/agent-management.md#refresh-context)，未刷新时由下一 Run 采用。模型从下一 Run 生效，默认能力选择供以后创建会话时采用。
- **管理 RA 的其他资源。** 通过内嵌 OIC SDK 提供 `remote-agent` App。管理员限定成员和目标范围，使用者选择获准的实例或操作。Agent 沿用工具搜索与 Code Mode。管理其他 Agent、投递消息、查询或控制运行、查看目录和管理插件可以分别授权。日常会话历史、直接收件和 Note 仍按当前会话或 Agent 的权限读取。
- **维护同一份定义。** 内置工具、WebUI/API、OI 管理操作和显式使用的 RA HOME 文件视图共享资源校验、修订和审计。普通项目文件不改变 RA 运行配置。模型无需选择文件路径或重复提交。停用原有特权模板，保留已有 Agent、历史和实际授权。[目标与验收](../../../spec/goals/agent-management.md) · [工具与旧配置迁移](../../../spec/reference/agent-management.md)

消费配置的插件包独立声明 `agent_config_schema`，其他提供方的模板也可预填相应字段。创建时按目标插件实例校验 `spec.extensions.<instance-id>`，宿主调用该实例时，只将当前 Agent 对应修订的那份数据传入其 `ctx.agent_config`。实例 Settings 继续由实例管理。同包的其他实例、同一实例处理的其他 Agent 各有自己的配置范围。

### Tool 与工具接入

Agent 可调用的操作统一称为 Tool。内置工具处理自我管理、会话、历史、Note、Goal 和上下文。宿主插件可在受限扩展点运行 Lua。外部设备、第三方 MCP 和需要操作执行环境的工具由 OI 发布，RA 从授权目录发现成员。模型无需配置传输方式或接触凭据。

Agent 和 Session 按应用或设备选项目、实例及操作。Agent 允许范围、Session 实选、当前授权和来源状态共同决定可用工具，RA 动态生成本轮 Env。每个 ToolCall 固定执行者与版本，派发时复核授权，回执按原调用接回。[项目与独立 App 实例](../oi-workspace-tools/design.md)

部署者可以在工具管理实例中维护显式成员表，组合来自不同来源的工具。Agent 可绑定整组或单项。若引用 OI 工具，仍须满足实例授权与会话选择，不得借工具集绕开这些限制。宿主按稳定 ID 去重，并按本轮授权、来源状态与绑定开启状态生成目录。初次应用时，明确不存在的成员使该修订无法生效，待发现的远端引用保留为待解析。生效后某个来源失联，集合保留该引用，其他获准成员仍可使用。撤下集合只撤其绑定与共用说明。[混合工具集规则](../../../spec/reference/tool-sources.md#mixed-toolset)

工作区获准的标准成员默认支持直接调用，有获准执行器时也可在 Code Mode 使用。独立 App 与工作区扩展成员默认用 `search_tools` 发现，再用 `code_exec`。缺少执行器时不把这些成员改成直接调用。内置工具仍按 RA 权限提供。[装配与命名](../../../spec/reference/oi-http-workspaces.md#tool-exposure)

### Skill

工作区按项目选择获准的 Skills。先用 `list_skills` 获取可见索引，按需用 `read_skill` 读取正文。修改后可用 `refresh_context({"scopes":["skills"]})` 刷新索引，已读正文需要重新读取。项目根、文件和权限由 OI 管理。[Skill 读取](../../../spec/reference/oi-http-workspaces.md#session-skills)

### System prompt section

Section 是插件贡献给 system prompt 的片段。宿主核对插件实例与适用范围，组装系统指令和动态片段。Run 受理时固定基础指令，获准刷新只影响后续新组装的 ModelCall。已有请求和在途工具保留原记录。[上下文刷新](../../../spec/architecture/runtime.md#run-tool-refresh)

## 云端运行需要覆盖的场景

1. 用户发起一次交办，Agent 可以经过多轮模型调用和工具调用，最终交付结果。
2. Agent 并行调用多个工具，各工具可以在不同时间、以不同顺序返回结果。
3. 异步工具可以先开始执行，稍后再把执行结果交回。
4. 获准的 Agent 可以在同一 Session 持续参与一项活动。它能在操作电脑的同时收到新要求，发现值得对方关注的事情时主动联系，遇到超出委托的选择先保留机会。暂时无事可做时可以放下工作，收到相关变化后接着做。

Agent 配置、模型每轮看到的消息列表（message list）和 LLM loop 需要一起设计。这些场景应由同一套可扩展、稳定的运行机制承载。

### 每轮模型输入可定制

message list 是一次模型调用的输入。外部可以在获准范围内从 Event 选择、排序和编辑材料。原始输入、宿主查询和模型调用分别保留来源与版本。外部编辑的保存协议仍待细化。

**同一个人可以在不同场合关注不同的材料。** One 的生活 Matter 和办理具体事情的 Matter 都沿用 RA 的 Session。主 Session 可以休息，接待邀请的 Session 仍能在首轮收到宿主按本次对象和受众筛过的少量环境线索，自己决定是否查原件。换话题或重新接续时，保留实际输入和操作记录，重新确定此刻可以看到什么。每次推理无需遍历环境、复制其他 Session 的对话或等待主 Session 分发。[宿主快照与历史工具](../../../spec/reference/contracts.md#host-context)

**过去怎样持续影响现在。** One 在生活 Matter 中整理经历、修订仍适用的认识，独立维护其证据、时效和受众。即便关闭按需回忆，接待新邀请的 Session 也能在第一次判断前看到获准的当前认识。RA 保留稳定的角色、原话与历史，单独接收[当前认知的完整投影](../../../spec/reference/contracts.md#current-cognition)。压缩历史、重启或更换模型后，每次新交办仍按当次授权组装。模型可以据此询问条件、调整计划或维持原决定。RA 不替它作取舍，也不为选择投影额外调用模型。

**根据新证据作答。** 一次工具批次结束后，下一次正常推理应能看到真实回执、宿主按当前权限更新的事实与尚未解决的问题。RA 负责保留批次边界和来源，接入方判断哪些材料可见，模型选择是否继续查证。普通问答无需额外推理。不得把工具目录当作已经读到的正文，或把同批两次调用当成先查后决定。

**用眼下的问题重新理解过去。** 读到新条款后，One 可以在已有回执里附上相关旧经历及其版本。RA 让同一 Session 在下一次推理里对照这些材料，允许模型直接决定、另查反例或说明仍不确定。检索、核实来源和筛选受众归宿主。RA 只记录哪份状态进入了哪次请求，不把检索命中或材料送达算作采纳。不得因此改变系统提示、用户原话或此前决定，也不单设回忆插件或必经的推理步骤。

**把后来才知道的事情留给以后的选择。** 新会话收到迟到的反馈时，One 可以指向原操作、其他可能来源和修正过的印象。面对不同项目，也可以从相似的取舍想起过去的后果。RA 要能核实第一次行动前和后续再判断时各自看到了哪个版本。允许当时还没有形成印象，也允许取得新依据后改变选择。对方为何回应、她当时期待什么、此刻愿意怎样做，均由接入方与模型判断。宿主只提供当时获准的依据，不把事后理解追写成原始动机。[对照验收](../../../spec/goals/project.md#feedback-tests)

**给交付留出机会。** 相同目录的重复发现不能耗尽剩余机会。新来源、分页和修订可继续核对。设置轮数上限时，在仍能使用工具的最后一轮提醒剩余额度，收尾只接受合法终答。正文中的工具标记绝不触发执行。若未能交付，保留实际进展、错误和用量，不用草稿代替答复。[批次与收尾](../../../spec/architecture/runtime.md#evidence-loop) · [宿主回执](../../../spec/reference/contracts.md#host-context) · [验收目标](../../../spec/goals/project.md#evidence-tests)

**原生音视频与换模型的目标。** 同一个 Agent 可以在不同 Session 中按任务选用不同能力。一次输入可保留文字、图片、音视频片段和工具结果的顺序与来源，按实际需要向获准模型提供原始材料。模型可直接结合画面与声音作判断。RA 能说明每次尝试实际交给模型哪部分材料、缺了什么。换模型或执行副本后，沿原 Session 的有效目标、授权、已执行动作与真实回执接手。供应方连接和模型内部状态可以丢弃。设备端持续观察和局部操作由获准的 OIApp 负责。[推理与恢复](../../../spec/architecture/runtime.md#multimodal) · [联验](../../../spec/goals/project.md#multimodal-tests)

loom-harness 提供可组合的上下文与 Agent 管理能力。外部应用决定从工作区的哪些位置发现指令、哪些路径适用，再经 Event 投递材料，或由获准插件贡献 section。宿主按作用域、权限和本轮输入版本完成组装。工作区文件的发现规则由接入方管理。跨 Session 的个人记忆由接入方组织。独立的 outcome 验收插件留待后续评估。

宿主可以在接近上下文预算前后台准备会话摘要，按覆盖范围复用或增量压缩。保留原事件，不能丢失正在等待的调用或活跃目标。[上下文压缩](../../../spec/architecture/runtime.md#活跃-goal-与上下文压缩)

### 从同一段历史探索不同方案

**目标。** 普通 RA Agent 即使没有 Matter 或 One，也可以从同一合法位置派生普通 Session，独立试想或按限额查证，再选择接回结果。Branch 只记录子 Session 与父历史切点的关系。长期收件和责任归 Matter，选定独立接续时可将新 Matter 绑定到原来的子 Session。父会话仍对原来信负责。RA 内置 `context.fork` 和 `context.join`，沿用 Session 和 Run 的执行机制，无需新插件或 OIApp。[派生与接回](../../../spec/architecture/runtime.md#context-branch) · [普通 RA 与 One 的验收](../../../spec/goals/project.md#branch-tests)

### Note 与大段文本

Agent 可用 `write_note(description, body)` 在当前 Session 新建 Markdown Note，按部署持久化。超出存储阈值的工具文本由宿主自动保存为 Note，原回执保留预览和稳定的 `note_ref`。Session 历史和结果 Event 可以引用同一份正文版本，换 worker 后仍可按原引用回读。图片及二进制附件继续按原有附件契约处理。

`search_notes(keyword?, cursor?, limit?)` 按描述查找当前 Session 可见的 Note，只返回元数据。取得 `note_ref` 后，模型可用 `read_note` 按页阅读，或用 `grep` 在正文查找字面文本并取得命中附近的原文。普通页默认最多 100 行，搜索页默认最多 10 处命中，两者的正文预算均至多 8 KiB。游标可在同一长行中接着读或搜。显式全文或指定结束行的精确读取受宿主预算约束，超限时返回正文大小和总行数。行号从正文第 1 行起算。读取沿用原引用。[写入、检索与读取契约](../../../spec/reference/contracts.md#notes)

### Rust 核心与 Lua 插件

Rust 宿主定义扩展点、授权范围和调用结果，内嵌 Core 负责插件通用机制。受限 Lua 插件在宿主扩展点内运行。模型提交的 Code Mode 程序另由 OI 执行，不能从插件运行环境取得设备访问能力。

第三方 Lua 插件可参与公开的上下文、模型调用和订阅扩展点。按启用实例与实际授权核对可用能力。[宿主和扩展](../../../spec/architecture/runtime.md#rust-宿主与-lua-插件)

获准插件按统一的订阅入口消费可见事件。推理和输入组装保留依赖顺序。[事件目录与订阅](../../../spec/reference/event-catalog.md)

### 对外 REST API 与插件服务

外部动作需要启动、改变或停止 Agent 的工作时，优先通过 Event 上报与定向投递表达。给已有 Run 补充输入、请求取消统一投给所属 Session，并关联原 `run_id`。这两项只提供事件入口。宿主核验目标与操作权限，按实际消费结果更新运行状态。查询以及 Agent、插件和 Settings 的资源管理沿用 REST。

客户端通过 REST 管理资源，运行中的实例用 `GET /api/openapi.json` 说明当前身份可用的入口。外部应用向 Agent 交办可以单独获授 `call_agent`，定向投给既有 Session 使用另授的 `send_message`。[接件与交付](../../../spec/architecture/oi-integration.md#inbound)

### 无会话解读

宿主可以请自己拥有的 Agent 用默认模型解读一批已获准的材料。每次请求只尝试一次，不引入 Session 历史、工具和备用路由。输出不完整时，宿主能区分截断、JSON 错误和其他无效结果，按自己的待办与预算决定下一批。RA 不补写残缺内容，也不替宿主确认材料已处理。[解读契约](../../../spec/reference/contracts.md#interpret)

### 输入框推荐

当前会话正常完成一轮时，WebUI 可自动请求一条下一句建议。推荐受当前用户与会话版本限制，历史会话不补跑。Tab 采纳只填入草稿，发送后才产生真实投递。[推荐契约](../../../spec/reference/contracts.md#输入框推荐)

### 投递安排

在实际投递与目标 Inbox 之前，harness 提供独立的一层，统一支持直接、定时和条件投递，并允许插件扩展。用户通过 REST API 管理配置，也可以授权 Agent 通过这一层的工具管理同一份配置。接入新的数据源后，可以选择该来源，将事件直接投递或按条件投递。Webhook 是后续接入的例子。用户可以编写脚本，自定义投递条件及命中后如何投递。通过 API 或 Agent 工具管理的都是该安排上的同一份规则。资源名称、字段与各类投递的组合方式见[投递安排草案](../../archive/loom-agent/2026-11-23-initial/overview.md#message-ingress)。

### 本期运行能力范围

本期支持把用户附件（包括图片）交给模型，以及按调用方约定的结构交付并校验最终结果。本期支持选择模型和按配置进行故障切换。专门的子 Agent 委派、父子 Run 调度，以及工作环境和文件检查点恢复暂缓。Session 管理与会话上下文分支保留各自已有的职责。

### 统一 Settings

harness 提供统一的 settings 注册与管理机制。插件包声明配置项，实例保存自己的设置。宿主通过 `/api/settings/{plugin}` 管理对应实例的配置，构建调用上下文时将该次生效的配置值提供给 `ctx`。调用重试或异步接续时沿用原调用固定的设置版本。

### 实例 HOME 与资源生效

单机在 `LOOM_HOME` 管理实例定义和状态。多副本共享逻辑 HOME，生效定义和历史修订由同一部署的 PostgreSQL 维护。模型、工具和插件按生效修订装配，Note 与附件按授权引用读取。[目录与资源归属](../../../spec/reference/home.md)

资源服务在写入时校验期望修订、内容、引用和权限，成功后才切换生效版本。`ra-home` 的文件路径寻址获准的 Agent 定义，不能访问 Pod 目录。失败时保留原生效版本并提供诊断。ToolCall 可追到实际采用的修订。

## 云端执行

每次 Run 归属一个 Session。普通交办可以在一次 Run 内完成。需要等待分支接回时，本次运行在工具组闭合后结束，后续用新 Run 接着处理原问题。交办给出要完成的工作及交付条件。用户当面提问，默认应向发问处答复。后台检查约定“只在失败时通知”，检查成功并保存结果即可完成。只接收资料的 Session 可以始终没有 Run。

逻辑事件总线承载外部输入与内部运行事实。事件送达后，按目标和关联找到相应的材料、调用或交办。worker 接手已有 Run 时，读取它的当前状态和已到的相关事实，同一 Run 按顺序提交决定。可以一次处理同一等待的多份回执，也可以直接派发已获准的动作、继续等待或完成交付。只有需要模型判断时，才由触发策略申请推理，输入策略据此组装该轮 message list。两项策略都走插件机制。[推理触发与输入组装](../../../spec/architecture/runtime.md)

单机默认以 SQLite 发件箱作为本地事件总线，可在同一 HOME 启动一个服务或多个 worker。需要 Redis Streams 的部署可通过环境变量选用。宿主将业务事实与待发布记录一起持久提交，按稳定的 `event_id` 分发。独立订阅各自记录处理进度，在业务处理结果持久提交后才确认消息。重复送达时，各订阅依自己的处理记录接续。部署可替换总线实现，插件沿用同一套事件订阅接口。对外托管通用订阅的范围仍待定。[事件分发与恢复](../../../spec/architecture/runtime.md#event-distribution)

客户端通过一个逻辑 API 交办和查询工作。默认启动一个 `loom-harness` 进程，同时承担 API 和执行职责，执行池有一个 worker。部署时可调整 worker 数量，也可用同一程序分开运行 API 与执行职责。worker 领取已就绪的 Run 步骤，同一订阅的多个 worker 竞争处理该订阅的事件。不同 Run 的就绪步骤可并行，同一 Run 按状态版本提交推进决定。长等待释放执行名额，条件满足后由可用 worker 接手。[执行池与部署](../../../spec/architecture/runtime.md#worker-pool)

等待工具、定时复查或用户批准时，Run 保留正在等的对象和接下来获准做的动作。真实回执或授权决定通过事件接回原调用，重启后仍可接续同一交办。异步工具按它承诺的结果判定完成，Run 则按交办的交付约定判断何时结束。需要通知时，由答复交付器跟进已准备好的结果，一次交付重试沿用原答复。

换 worker 时，若外部服务可能已创建作业、首个受理回执却丢失，宿主按原 ToolCall 核实。只有外部服务保证同一有效键与原参数仍对应同一作业时才可重交。查询和安全重交均不可行时保留“结果待核实”，Goal 沿用此状态。[首个受理回执丢失的恢复与验收](../../../spec/reference/contracts.md#外部工具的恢复能力)

[运行时序](../../../spec/architecture/runtime.md) · [跨部署时序](../../../spec/architecture/oi-integration.md)

### 持续参与一项活动（目标）

工作 Agent 的 Session 可以延续很多次交办。接入方通过原交办说明行动意图、已给的裁量和需要一起决定的部分，随时收窄或调整。RA 让承办者按最新有效要求观察、判断、经 OI 操作、核对效果，必要时等待答复。同一 Session 换模型或执行副本后，仍要知道哪些输入已发、哪些结果未知、哪些事已留给别人。它无需长期占住一个 worker。一次 Run 仍只对本次交办负责。

**从一次交办到能再用的方法。** 承办者可以从实际失败中提出“看错了什么、没做好哪一步”，自己或委托获准的编程 Agent 用 Code Mode 写出观察和操作程序。作者、使用者可以用不同的模型和 Session。RA 能交给下一位承办者本次问题、可用证据、程序修订与真实结果，不传递作者的权限。高频感知与及时停止留在设备端。[跨 Session 复用](../../../spec/architecture/runtime.md#program-reuse) · [魔兽世界联验](../../../spec/goals/project.md#program-trial)

**同一个意图可以在不同部署下执行。** 工作 Agent 指明要操作哪台电脑、做什么、什么时候必须停。Code Mode 和 computer-use 在同一台电脑或分处两台时，模型都用同一份工具契约，无需选择传输方式。优先就近执行。跨机时要能说明哪些材料可传、当前还能做什么。持续执行需单独核准。RA 等待关键变化和实际结果，换人接手前能查清原操作是否已停、哪些效果还没证实。[持续执行与交接](../../../spec/architecture/runtime.md#continuous-program) · [同机与跨机联验](../../../spec/goals/project.md#placement-trial)

[持续参与与及时改口](../../../spec/architecture/runtime.md#continuous-session) · [同玩 MC 盖桥验收](../../../spec/goals/project.md#continuous-session-tests)

### 普通交办与 Goal 续跑

普通交办中，模型正常给出最终答复、本轮没有请求工具，且交办所需的结果都已就绪时，宿主按原约定校验和交付。用户只要测试作业号，交付作业号即可。用户要最终报告，普通 Run 就按已登记的作业等待，收到报告后继续。

首版提供可选的官方 Goal 插件。调用方在发起交办时显式选用，把目标和完成条件交给同一个 Run。模型准备交付时，如果目标仍有可推进的工作，插件可请求在原 Run 再推理一轮。遇到必须等待的结果，宿主保存等待，收到回执后再推进。模型依据实际产物、测试等证据显式标记目标完成，宿主按交付约定收尾。取消生效或约定的预算耗尽时，宿主停止续跑并记录原因。跨多个独立 Run 的目标留待出现相应用例时再评估。

宿主用原 Run 的内部推理请求 Event 记录续跑决定。为活跃 Goal 工作的每次主模型调用都带上本轮有效的目标和完成条件，即使历史已经压缩。只有 Goal 主动续跑才追加角色为 `user`、来源为 `goal` 的内部说明，随该次 ModelCall 留档。工具回执唤醒原 Run 时，模型按原目标和刚返回的证据判断下一步。摘要完成只恢复对应的输入构建，压缩期间已生效的用户修改和取消仍由原 Run 处理。见[运行规范](../../../spec/architecture/runtime.md#活跃-goal-与上下文压缩)。

## 外部接入边界

[Chat](https://github.com/wyw-ai/loom-chat) 维护 Actor 在 Scope 中的成员关系和消息。RA 维护 Agent 与私有 Session，接入方核验参与身份、授权及回复去向。一个聊天空间可以涉及多次工作，Session 的历史不会随对外署名共享。用户可以在私聊或群聊中直接交办工作，Agent 按已有授权使用工具。聊天页签展示人与 Agent 之间的对话，独立的工作会话在 Agent 页签管理。

### One 的宿主需求

One 自己组织 Matter、注意力和个人经历。RA 提供通用的投递、会话和推理能力。已确定事项的交办沿 [Matter 收件与交接](../../../spec/reference/contracts.md#matter)接续。RA 原生 Chat 按[本方交流关联与接待](../../../spec/reference/matter-routing.md)分配新来信。由 One 接手的入口遵守 One 的[收件要求](https://github.com/wyw-ai/loom-one/blob/main/docs/architecture/session-inbox.md)，同一接收身份与场合只启用一条执行路径。[按场合接件](../../../spec/architecture/oi-integration.md#inbound)仍可独立使用。

没有来信、现场变化或到期交办时，One 也能为自己留出思考的时间。One 按生活节奏和预算决定何时思考，选取这次自然想起且允许使用的材料，交给生活 Matter 当前的 Session。RA 负责可靠接续、按来源组装输入和保留真实回执。私人思考可以直接结束。要联系别人，需另行发起获准的发送操作。普通 Agent 无需随之启用后台推理。[私人思考与主动联系](../../../spec/architecture/runtime.md#private-reflection) · [验收目标](../../../spec/goals/project.md#private-reflection-tests)

## 独立参与 Chat

RA 安装官方 Chat 插件并连接获准的 Chat 接收网关后，用户可以在网页选择两名新建的 Agent 加入同一群。身份、收件和私有会话由插件准备，成员与历史由 Chat 维护。两名 Agent 可以互相提及、引用回复、选择沉默，不依赖 One 或每次启动时的工具探测。见[参与策略与验收](../../../spec/goals/project.md#agent-chat)。


### 两种上下文组织方式与交流延续

工作入口允许用户直接指定 Session。Chat 入口使用 Matter，实际推理仍由 Session 和 Run 承担。两种方式可在同一 Agent 并存，工作区和工具都按原授权使用。聊天列表只按实际群和私聊展示，接待、认领、转交、重建都不增加聊天入口。

每名接收者独立决定归属。已确认的交流沿本方回程续办。其余输入由本地受限函数给出候选或交给本场合空闲 Matter。接待可以直接办理、询问、原地认领、独立开事或分给已有事项。主 Matter 可在明确授权后复盘和修订自己的程序，不参与每一封来信。没有 One 也能工作。

验收采用三名 Agent 同在两个群，同时三对私聊，多件事并行。无界面引用、回报次序相反时仍能接续，去掉所有关联时能从确定的待答条件继续或在歧义时澄清。切换受众、修改策略、重投和交接后都不得泄露其他聊天或重复执行。不得为路由额外启动分类模型。
