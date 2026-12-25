# RA 通过 OIC SDK 双向接入 OIS

<a id="instance-catalog"></a>

## 从外部实例到本轮工具（目标，待实现）

RA 经 OIC SDK 使用获授权的实例成员，也能将自身的 `remote-agent` App 登记给 OIS。按[实例发布契约](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/reference/service.md#instance-publication)，OIS 独立完成发布、授权、订阅和路由，无须 RA 创建 Service。当前上线版仍使用 [Service 目录](../reference/oi-http-workspaces.md#service-baseline)。

1. **设备和提供方。** OIC 或嵌入 SDK 的宿主登记就绪实例。OIS 根据真实来源和发布策略自动更新可发现成员。消费权限逐项核验。RA 掉线不影响设备侧实例或其他 OI 客户端。
2. **连接和选择。** `internal-tools` 按连接与消费身份同步目录，`workspace` 解释项目绑定。Agent 与 Session 编辑器对[同一份选择](../reference/oi-http-workspaces.md#app-selection)按应用或设备分组，管理页与模型使用各自的授权。
3. **执行。** Run 按有效交集固定工具目录。Env、原生签名、搜索和 Code Mode 子调用都从同一修订产生。模型选择操作与目标，宿主复核原绑定，OIS 核验并将调用送到实际实例。工作区管理 App 不逐条中转文件和 Shell 操作。
4. **反向接入。** 外部消费方经自身授权发现 RA 已登记的 Action 或 Event。管理、交办与已知会话投递由 RA 复核实际目标，消费身份无权借此指定任意 Agent 或会话。

RA 用 [HTTP 适配器](../../../src/catalog/oi_http.rs)发现、配对并读取授权目录。完成原生绑定的调用走[内嵌 SDK](../../../src/store/native.rs)。下图描述这一主路径。管理操作另见[统一管理入口](#ra-management)。

```mermaid
flowchart TB
    subgraph RA["Remote Agent · ra-a"]
        UI["WebUI / 管理 API"]
        Run["Agent · Session · Run"]
        T["工具目录与 ToolCall"]
        I["Agent 入口与 Inbox"]
        SDK["内嵌 OIC SDK"]
        R["本进程 Loom Core"]
        UI <-->|对话与输出| Run
        Run <-->|工具请求与结果| T
        T <--> B["RA 内置工具 · 自我管理、目录、历史、Note、Goal"]
        B -->|当前 Agent| V["RA 资源管理"]
        UI -->|管理| V
        T <-->|调用实例成员| SDK
        UI <-->|工作区管理| SDK
        SDK <--> A["remote-agent App"]
        A <-->|管理操作| V
        A <-->|交办与会话消息| I
        I -->|Delivery| Run
        SDK <--> R
    end
    X[("office · Redis Streams")]
    subgraph OIS["OIS · ois-office"]
        C["内嵌 Loom Core"]
        S["实例登记、授权目录与调用管理"]
        H["通道管理"]
        S <--> C
        C <--> H
    end
    subgraph Host["设备 Host"]
        O["独立 OIC"]
        F["文件 App"]
        W["规则 App"]
        O <--> M["内置 oic 管理 App"]
        O <--> F
        O <--> W
    end
    SDK <-->|HTTP 发现、配对与目录| S
    R <-->|命令、回执与获准事实| X
    X <--> C
    H <-->|WS / WSS| O
```

<a id="device-join"></a>
## 发行版和插件边界

联合部署脚本装配 OIS、本机 OIC、默认工作区和 Code Mode。Code Mode 是默认执行能力，普通外接电脑接入时无需再装一份。RA 运行时按 Agent 和 Session 装配插件提供的目录，设备注册和本机安装不进入推理循环。

* WebUI 提供管理员操作、安装命令和接入状态。签发仅通过管理 API，模型不获得设备邀请或长期凭据。
* 官方 internal-tools 插件的原生适配层绑定 OIS 实例、受托邀请和授权目录。workspace 插件校验工作区元数据和目标身份，再复用现有的多选、默认项及调用前复核。禁用相关插件时拒绝签发。
* OIS 只接收不透明的授权对象标记。用户与 Agent 的映射由 RA 维护。OIC 自主管理设备和工作区。消费产品下线不应影响 OI 自身的独立运行。

## 谁负责什么

| 组件 | 负责的决定和状态 |
| --- | --- |
| RA 宿主及插件 | 管理 Agent、Session、Delivery、Run、模型和上下文。确定每轮工具范围、授权、审批及等待条件。选定可以对外开放的入口和事实。 |
| OIC SDK | 实现 [OIS 接入协议](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/reference/ois-access.md)。处理身份、登记、订阅、调用与回执，复用 RA 进程内的 Core。RA 无需额外启动 OIC 进程来发布入口。 |
| 独立 OIC | 复用相同协议，提供通用安装和实例托管能力。工作区由 Host 上的 Workspace OIApp 组织。独立 OIC 的内置 `oic` 管理 App 和本机 CLI 共用宿主管理逻辑。Agent 通过获准的设备管理 Action 远程配置和安装。 |
| OIS | 按通用规则核验登记、发布、消费、订阅及调用权限，传递发布者的契约元数据。维护固定来源、绑定修订、调用与反向路径。不解析 Agent 的私有会话。 |
| Loom Core | 提供事务发件箱、订阅进度、路由、重投、回执关联及插件运行库。RA 定义上下文、Goal 等扩展点与授权，Core 管理插件版本、实例和受限 Lua 调用。 |

<a id="actor-identity"></a>

## 跨部署调用的身份（目标，待实现）

**现状。** [RA 出站代码](../../../src/store/native.rs)在调用指定的 `remote-agent` 和 `ra-home` SDK 目标时注入 `caller`，包含部署、所有者和 Agent ID。OIS 受信转发时带上 `caller_peer`，[目标 RA](../../../src/store/native/management.rs)核对入口绑定及真实归属。下述目标采用 [Core 身份契约](https://github.com/wyw-ai/loom-core/blob/main/docs/spec/identity.md)，切换后只接受统一位置，不并写或回退到上述字段。

**出具身份。** RA 为其管理的 Agent 分配稳定的 `ActorRef = {issuer, subject}`。两项均为区分大小写的非空字符串，不能含空白。发行方在受信范围内唯一，同一发行方不得把一个主体标识分配给不同对象。RA 持久维护该引用到逻辑部署、所有者与 Agent 实体的绑定，所有副本共用。换 Pod、模型或 Session 保留同一身份。删除、转让或同名重建时必须阻止原 Run 和原绑定继续行权。宿主按绑定查归属，不能从显示名或字符串片段推断。

**随调用传递。** 跨部署命令需要主体时，宿主把 `InvocationContext` 放在 `payload.invocation`，与 `arguments` 分离。入口按契约决定是否需要主体，普通命令和事件无需一律携带。模型、Lua、外部消息正文都不能提供可信身份。

| 字段 | 由谁填写，如何解释 |
| --- | --- |
| `caller`（必填） | 本次实际行为主体的 ActorRef。RA 从受信 Run 确定 Agent，直接调用和代为派发的 Code Mode 子调用都保留它。透明中转逐跳核验后保留原主体。接件 Agent 独立决定再发起操作时，使用自己的身份。 |
| `on_behalf_of`（可选） | 此次受托代表的主体引用。按当前操作、目标、范围和期限核验委托。更换代发 Agent 时，对外身份可以保持不变，新调用者须独立获准。接件、转发及引用原消息都不自动产生新委托。 |
| `initiator`（可选） | 可核实且允许披露的最初发起者引用，只用于追溯。无法确认时省略。 |

**入站核验。** Peer 验签确认相邻端点，`principal` 确定服务调用凭据对应的主体。目标 RA 还须验证发行方、受信转发路径、实际调用者及委托，按入口策略复核实例操作与本地资源权限。需要身份的入口缺乏可信证明时拒绝，不降为服务身份。用实际调用者的部署、所有者和 Agent 绑定识别自改，即使代理他人或经文件入口也执行[相同的字段限制](../reference/agent-management.md#revisions)。

**隔离与重送。** 保留 Core 原请求作用域和 `principal`，将完整调用上下文与目标绑定、参数一起固定。同键改身份或参数即冲突，返回已有结果前复核读取权。交办的 `decision_id` 去重与 `occasion_key` 私有会话选择都要区分受信来源、服务主体、入口、目标范围及实际调用者。不同被代表方也不得共用私有会话。回执沿原请求返回，不按署名或发起人改道。[验收](../goals/project.md#actor-tests)

<a id="deployment"></a>

## 部署组合和首次初始化

**组件由各自项目交付，组合由 RA 发行程序编排。** OI 保持[独立部署能力](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/architecture/system.md#deployment)。手动部署可运行平台安装脚本，自动部署使用 `docker compose up -d`。两者使用相同的组件版本、初始化输入与验收规则。Core 随进程加载，无单独服务。安装脚本不进入 RA Server 或应用 Bundle。

| 选择 | 发行程序负责 | 操作者负责 |
| --- | --- | --- |
| 新建 RA + OI | 准备持久化、PostgreSQL、Redis、OIS、独立 OIC、RA 及 WebUI，按批准的组合准备执行器和本机工作区 | 认领管理身份、配置模型，按需要指定安装位置、允许的目录和授权范围 |
| 复用现有 OIS | 只安装 RA 所需组件，按稳定 OIS 身份配对并检查已发布的执行器和项目。缺项可用获准的 OI 安装路径补齐 | 提供 OIS 地址，确认所需消费或发布权限。不会改写已有 OI 的管理员、策略和服务 |
| 后续加入设备 | 设备只需独立 OIC，使用 WS/WSS。授权目录就绪后 RA 自动同步 | 安装 OIC、填 OIS 地址并确认设备管理范围。无需给每台设备部署 RA、Code Mode、Registry 或工作区 |

### 初始化顺序

1. **确定部署和资源归属。** 记录新建与复用的资源。RA、OIS 和 Redis 默认在互通网络中；可共用基础设施，各自保留状态、身份和命名空间。创建或连接后端、迁移并检查就绪。集群按逻辑部署协调一次初始化，不能由每个 Pod 重置配置。
2. **建立连接。** OIS 可用后，独立 OIC 按批准范围登记 Host 与内置管理成员。允许远程管理时，RA 另按[接入策略或明确选择](../reference/oi-http-workspaces.md#package-manager)把对应成员提供给获准的管理 Agent 与会话。RA 后台通过 HTTP 发现并配对，核对 OIS 实例、原生通信域和受限身份，经 Core 核验请求和回执。目录可达和实际可调用分别检查。未给管理授权时不得自行扩大范围。
3. **先准备执行器。** 完整组合用 OIC 本机安装逻辑读取随发行物提供的 `code-mode` 包，创建实例并检查 `execute` 的发布、委托能力及本部署的使用权。复用已有 OIS 时优先核对已选可信执行器。首次安装不依赖 `code_exec`、远程装包工具或 Registry。缺少执行器时说明阻塞项和本机修复路径，保留对话和可用的直接工具。
4. **准备项目和 HOME。** 标准组合在指定的独立 OIC 上安装 Workspace Bundle，由 `workspace` 创建默认项目并绑定实际执行成员，容器内只使用获准挂载。执行器独立于四包 Bundle。需要文件维护时，RA 通过内嵌 SDK 按授权登记一份逻辑 [RA HOME 文件视图](../reference/home.md#ra-home)。文件视图与管理 App 分别开放，均不作为自我管理的前置条件。复用已有 OIS 时按选择启用这些能力。
5. **核对用户可见结果。** 读取实际授权目录，检查初始 Agent、模型、执行器、工作区和各自发布情况。安装记录、服务就绪和目标用户可调用分别报告。缺项可从已确认步骤接续。重跑、扩容或升级沿用原绑定，尊重手工停用、删除和撤权。移除组合时保留外部复用的 OI 与用户资料。[部署验收](../goals/project.md#deployment-tests)

<a id="install-and-use"></a>

## 从安装请求到当前对话第一次调用

只有明确要求“安装并使用”或既有策略覆盖时，才把应用发布、消费授权、Agent 允许范围和发起 Session 选择纳入同一份变更计划。RA 在本地关联安装计划、发起身份、别名及会话，OIS 处理实例登记与授权，无需承载 RA 的 Session。图中省略传输、执行器及各次回执的中转。

```mermaid
sequenceDiagram
    actor U as 用户
    participant R as RA 与当前 Agent
    participant S as OIS
    participant C as canfuu-windows 内置 oic
    participant B as Browser 实例
    U->>R: 装 Browser 并打开 GitHub
    R->>S: 经已选管理成员查重并预览
    S->>C: plan_install
    C-->>S: 固定来源、版本、实例和预期成员
    S-->>R: 计划及发布与消费条件
    opt 已有授权没有覆盖全部变更
        R->>U: 合并列出缺项和会话影响
        U-->>R: 在本人权限内确认
    end
    R->>S: 授权齐备后提交原计划
    S->>C: install_app(plan_id)
    C->>B: 校验并安装，按需启动
    B-->>C: 实际登记 create_session 和 open_tab
    C->>S: 登记就绪实例和实际成员
    S->>S: 按策略自动发布，独立核对消费授权
    S-->>R: 分项回执及获准目录变更
    R->>R: 核对实际来源和批准范围，选入发起会话
    R->>R: refresh_context（tools），下一次模型调用采用新修订
    R->>S: 搜索后经 code_exec 调用 create_session
    S->>C: 按浏览器成员绑定派发
    C->>B: 创建临时浏览器会话
    B-->>C: 浏览器会话 ID
    C-->>S: 关联原调用
    S-->>R: 返回浏览器会话 ID
    R->>S: 用该 ID 调用 open_tab
    S->>C: 派发至同一设备与实例
    C->>B: 打开 https://github.com/
    B-->>C: 标签、HTTP 状态、导航阶段及最终 URL
    C-->>S: 关联原调用
    S-->>R: 返回导航结果
    R-->>U: 按实际结果回复
```

- **批准的是具体变更。** 同一人拥有全部缺项的决定权时只需确认一次，多方管理则分别满足各方授权。只有被批准的真实 Host、实例和成员匹配才能接入。发布修订尚未可见时按原计划核对，不能重装。范围变化、别名冲突、主动移除或撤权时停止受影响的步骤。
- **单独刷新工具。** 变更事件只触发同步。`refresh_context({"scopes":["tools"]})` 由 RA 处理，成功后在原 Run 的下一次 ModelCall 更新原生签名、搜索目录和 Lua 委托可见的目标。审批、重试和在途脚本仍绑定各自的原修订。[刷新契约](../reference/oi-http-workspaces.md#refresh-tools)
- **从原记录接续。** Run 停止后，迟到的发布或安装结果只用于核对；不能据此自动选入或打开网页。重启后按持久化的计划、请求和目录修订去重。Browser 的 `session_id` 由目标实例返回，禁止把 RA 对话 ID 填进去。[Windows 验收](../goals/oi-http-workspaces.md#windows-bundle)

<a id="storage"></a>

## RA 如何接入 Core 存储

[数据库入口](../../../src/database.rs)在单机使用 `LOOM_HOME/state/loom.db`，设置 `LOOM_DATABASE_URL` 时按 `LOOM_NAMESPACE` 接入 PostgreSQL。RA 运行状态与内嵌 Core 复用选定后端和[宿主事务](../../../src/store.rs)。无需再为 Core 配置一份数据库。[Core 存储契约](https://github.com/wyw-ai/loom-core/blob/main/docs/spec/storage.md)

- **表和迁移的归属。** RA 管理 Agent、Session、Run、ToolCall 和 Delivery 等业务表及其迁移。Core 管理自己的内部表、版本和迁移。RA 通过 Core 接口读写通用状态，旧 HOME 升级时沿用[原运行记录和进度](#共用-core-时的兼容边界)。
- **共同提交。** RA 开启本地事务，将同一事务交给 Core。发送时，ToolCall 与待发命令一起保存。收件时，Core 的去重记录与 RA 的业务结果、待发回执一起保存。由 RA 统一提交或回滚，提交后才允许发布或确认传输。OIS 独立完成自己的本地事务。
- **按逻辑部署共享。** 同一逻辑部署的实例使用同一权威数据库和稳定的 `namespace` 共享 Core 状态，每个实例保留独立身份。RA 与 OIS 即使共用物理数据库也使用不同的 `namespace`，仍通过 Redis Streams 通信。相同的库地址或 Redis 连接都不授予访问另一部署状态的权限。
- **副本接手。** 同部署各实例还要共享业务状态、租约、插件修订、Note 和附件。见[运行约束](runtime.md#multi-pod)与[浏览器联验](../../acceptance/core-oi-results.md#故障恢复与隔离)。同库的多进程实测不能代替目标环境的故障演练。

<a id="registration"></a>

## 配对、登记与撤销

1. RA 保留[输入 URL、配对与同步目录](../reference/oi-http-workspaces.md#connection)的流程。原生配对另确定通信域、双方逻辑端点、受限传输身份与允许的方向。SDK 经本进程 Core 直连所选 OIS 的 Redis Streams。各 OIS 分开保存身份、授权、进度和在途请求。模型、插件脚本与对端 App 均拿不到 Redis 凭据。
2. **消费和发布分别授权。** 只接入工作区的 RA 不登记任何对外入口。获准开放时，RA 选定入口、允许的调用者和材料范围，通过 SDK 登记稳定通道下的 App、Action 和可选 Event 契约。OIS 核验后按允许范围自动发布实际成员。获准调用某个 Action 不附带订阅其运行事件、读取 Session 或枚举其他 Agent 的权限。无需模拟本地 worker、加载 App 清单或另建接入方类型。
3. 同一部署的实例启动、扩缩或重连沿用原逻辑身份。登记变更带修订，停用、撤权或删除入口立即阻止相关新调用。OIS 同步可用性和发布状态，RA 在收件时也检查。单个副本离开不应撤销其余健康副本的登记。已受理的请求仍按原绑定核对，旧请求不得交给同名新入口。
4. [固定来源与路由](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/reference/ois-access.md#routing)按同一套规则处理。实例的 Action 绑定通道、稳定实例、具体操作与执行范围，传输不改变其身份。Windows 的独占连接需要当前持有者。多个 RA 实例如共享同一份权威状态、具备相同处理资格且无需独占资源，可以竞争消费同一订阅。Run 依原租约和版本推进，Session 不固定在收件进程。

**工作区发现。** 工作区契约由 Workspace OIApp 和 RA 工作区插件解释。前者决定项目与实例成员的对应关系，后者按[授权目录和实际来源](../reference/oi-http-workspaces.md#catalog)区分管理入口和项目候选。SDK 和 OIS 只需处理通用绑定。RA 的单机和多 Pod 部署都从目录发现已有发布，安装和初始化由目标 Host 单独完成。

<a id="outbound"></a>

## 发出调用并继续原 Run

以 `office` 域中的 `project-docs.read_file` 为例。已发现的来源为 `(windows, files-a, read_file)`，资源键为 `channel:windows`。下图省略已完成的 HTTP 发现与配对。

```mermaid
sequenceDiagram
    participant R as RA 运行时
    participant A as OIC SDK 与 RA Core
    participant X as OIS Redis
    participant O as OIS 与 Core
    participant H as Windows OIC 与 App
    R->>A: 本地事务登记 ToolCall 与待发命令
    A->>X: req-41，目标 ois-office，附固定绑定
    X->>O: 定向交给当前持有者
    O->>O: 复核来源、授权、修订、期限与代次
    O->>H: WS 调用 call-97 读取 README.md
    H-->>O: 原连接返回执行结果
    O->>O: 保存结果与待发回执
    O-->>X: req-41 的定向回执
    X-->>A: 交回 ra-a
    A-->>R: 核实后提交 ToolCall、历史和本地事件
    R->>R: runtime 检查本轮等待条件
```

- **发起。** 保持[项目和 App 实例的多选及名称映射](../reference/oi-http-workspaces.md#selection)。RA 复核本轮工具快照、当前授权和审批，在本地事务中保存 ToolCall 的外发状态、稳定请求键和待发命令。SDK 从获准绑定带入预期来源、资源键与绑定修订。等外部结果时，Run 可释放执行名额，SDK 继续处理其他消息。工作区管理页复用同一调用路径，关联操作者的管理请求，无需创建 Run。
- **归位。** 模型调用标识、RA ToolCall、Core `request_id`、OIS `call_id` 分别关联。按域、可信对端、请求和回执序号核实，拒绝错误来源，忽略重复或倒退的进度，隔离冲突终态。读取文件需要实际结果，受理或传输确认均不能代替文件内容。
- **续跑。** RA 在收件事务内写原调用、历史及本地运行事件，提交后才确认传输。沿用[等待与回执检查](../../../src/store/work.rs)，`runtime` 消费 `tool.result_received` 及 Run 进入等待时都检查同一批调用。整组条件满足才恢复原 Run 一次。已取消的 Run 可核对迟到结果，不因该结果恢复执行。
- **故障。** 可证未派发时按原键和期限接续。若可能已执行，向原 OIS 核对。无法确认则保留 `unknown`，不换协议、换实例或新建请求重做。旧 OIS 可在发起前选定兼容 HTTP 路径。原生路径与 HTTP 不能对同一操作各发一次。

<a id="model-use"></a>

### 对话推理和单次模型请求

[RA 模型客户端](../../../src/context/model.rs)按路由直连模型端点，宿主负责上下文、流式回复和工具循环。接入 Magpie 时，RA 可使用已配置的 lane。[`magpie-use`](https://github.com/wyw-ai/loom-magpie-use/blob/main/docs/spec/README.md) 的 29 个 Action 管理网关并查询用量。规则或应用只需一次受限推理时，目标是调用已授权的 [`model-use` 成员](https://github.com/wyw-ai/loom-oi-apps/blob/main/docs/spec/reference/model-use.md)，无需启动 Run 或取得网关管理权。RA 经工具调用它时按原 ToolCall 收件，不另开推理 API。

**One 管理预算时的对接目标，待联验。** RA 对自己的模型请求负责，受托执行单次推理的 App 对它发出的请求负责。执行方固定逻辑 `request_id`，与 Core 请求分开关联。每次实际上游尝试有独立 `attempt_id`，发出前向 [One](https://github.com/wyw-ai/loom-one/blob/main/docs/architecture/resources-and-models.md#magpie) 核准身份、用途、来源、路由修订和额度。核准重送沿用原尝试。真实重试或切换来源重新核准，无法锁定预留账户或排除未批准的回退就等待或改选获准路线。

每次尝试按可验证的网关标识回填实际模型、来源、计量和结果。RA 保存工具回执与尝试的关联，One 按尝试核销一次。并发时不能用 Session 最后一次路由归账。可能已消耗但回执不明时保留待核对项，先对账再决定能否重发。Run 已取消也要核销迟到用量。

<a id="code-mode"></a>

## Code Mode 如何组合本轮工具

[现行派发](../../../src/engine/tools/delegation.rs)把模型的 `code_exec` 委托给获准的 OI 执行器。交付程序缺少执行器时报告不可用，进程内执行仅供历史调试夹具。官方 [`code-mode` OIApp](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/reference/code-mode.md) 提供受限运行环境和程序管理。Core 的 Lua 插件运行库继续服务于宿主扩展点。模型代码无法取得插件上下文、宿主凭据或任意网络、文件访问权。

### 临时执行

1. **固定工具视图。** RA 按[本轮目录](../reference/oi-http-workspaces.md#tool-exposure)解析授权的执行器和候选工具。`search_tools`、`direct` 与 Lua 依据同一份映射解析模型工具名和 `target`。模型按操作选目标，内部 ID 留给宿主核权及追溯。授权快照是上限，当前权限仍须满足。每次 ModelCall 和父委托固定各自的目录修订。获准的新成员可经[主动刷新](../reference/oi-http-workspaces.md#refresh-tools)在下次模型请求使用，未刷新则在下一 Run 装配。不能因为选择了两个 OIS，就自动允许它们共享数据。
2. **登记外层调用。** 保留模型的 `code_exec({code})`，允许另传结构化 `input`，省略时使用空对象。RA 持久登记外层 ToolCall，经原生调用路径请求已选 `code-mode` 实例的 `execute(code, input)`。委托随受信调用上下文传递，限定父请求、执行实例、可用工具及绑定、期限和调用预算。模型不能在 `input` 中扩大范围。RA 保留执行标识与父调用的对应关系。
3. **逐项委托。** `tools.call` 和 `tools.parallel` 的每个子请求分别核验。以父调用和稳定子请求标识判重，同键异参拒绝。每项保留独立 ToolCall、实际绑定、审批依据、执行 ID 与回执。等待审批和工具结果期间，程序可以挂起，SDK 继续收包。
4. **恢复外层。** 子结果先交给等待它的程序。RA 按授权记录可见结果或受限引用。程序汇总后，只有外层工具结果进入对应模型请求的历史。子调用回执和审批结果都不会自行开启新一轮推理。

### 子请求由谁派发

| 条件 | 路径 |
| --- | --- |
| 同一操作的所有候选目标和执行器同属一个 OIS，且能等价执行本轮约束、审批及审计 | OIS 校验委托和当前授权，按委托提供的候选集核对目标，按固定来源调用实例成员。先持久登记子请求，再派发。将可核验的子调用记录及回执按父请求返回，RA 据此关联子 ToolCall，不二次派发。 |
| 任一候选跨 OIS，或需要 RA 判定工作区、确认审批等 | 执行器经自身 OIS 和 OIC SDK 回调原 RA 的受限委托入口。RA 核验父调用仍有效，按父委托固定的目录修订解析名称和目标，复核参数、权限和结果共享范围，登记子 ToolCall。通过目标 OIS 对应的绑定[发起调用](#outbound)，再按原委托返回获准结果。 |
| 缺少有效委托、无法保证所需约束或不允许执行器接收所需数据 | 拒绝相应操作，告知原因。不得向执行器交出另一个 OIS 的凭据、改用执行器自身的广泛权限或退回 RA 本机执行。 |

例如执行器在 A 域，脚本要读 B 域的 `README.md`。A 只持有本次委托。只有获准将文件内容交给 A，RA 才向 B 发起读取。回传时再次核验可见范围。回调仅处理可验证的在途父请求，不经 `call_agent`，无需开放 Agent 入口，不能凭一个工具名称或 Session ID 发起任意调用。

Run 取消、委托到期或撤权后停止受理相应新子调用。向 OI 请求取消在途工作，按原标识核对实际结果。若某项写入可能成功，保留 `unknown`，禁止重跑包含它的脚本。迟到回执可以补齐记录，不能恢复已取消的 Run。

### 保存并复用程序

模型在取得对应管理 Action 后，可以保存源码、输入输出契约及说明，测试指定修订，再将修订发布为该 App 实例的 Action。OIS 核对实际登记与发布策略，谁能使用由消费授权决定。RA 复用实例操作的搜索、选择和工具命名规则。发布本身不切换运行目录；主动刷新也不改变旧委托。已受理调用按原修订核对，旧绑定失效时不得改派新版本。

以 [`read_pair` 示例](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/reference/code-mode.md) 为例，第二个 Session 选择并获授 `utilities` 的该成员。App 为 `code-mode`，发布名为 `read_pair`。新 Run 通过 `search_tools` 找到 `code_mode_read_pair`。当目标唯一且签名允许省略 `target` 时，在 `code_exec` 中调用 `return tools.call("code_mode_read_pair", {left = "a.md", right = "b.md"})`。两个读取步骤由已发布程序执行，模型无需取得原脚本或底层文件工具的直接权限。

已发布程序使用独立的受限身份和明确绑定的依赖，不依赖创建者的临时委托、会话别名映射或凭据。其他 Session 可以只获授调用权，源码管理权和依赖的直接调用权需单独授权。RA 记录本次 Action 的调用及程序修订，内部执行明细按可见范围查询。[联验场景](../goals/project.md#code-mode-acceptance)

<a id="execution-placement"></a>

### 持续执行的授权与位置（目标，待实现）

**谁核准，谁选路。** 上表中，同属一个 OIS 的执行器和目标可能在不同电脑上。OIS 核准调用者、实例成员、固定来源与修订，OIC 再按[实际实例与连接归属](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/architecture/host-events.md#local-routing)选择路径。RA 和模型均不指定本机地址，不为同一工具生成本地和远程两个名字。

- **先确定程序在哪里运行。** 提交前优先从已安装、获准、具备所需修订和能力的 Code Mode 实例中选目标设备上的实例。管理程序的实例可以在别处。远程执行还要核对跨机数据去向、控制范围和时效。缺少合格实例就报告缺口，不自行搬运程序、更换设备或改用另一来源。
- **再核对依赖如何送达。** 同一有效 OIC 管理两端且授权允许时，普通 Action 可由 OIC 本地转交，应用沿用原契约。持续取帧和输入还须两端支持相应能力。不同 OIC 按 OIS 核准的跨机路径通信。路径失效时只能采用仍满足原约束且已获准的方式，无法保证时暂停相应操作。临时子请求跨 OIS 仍走上表的委托入口，不能把这条路径留给独立运行的程序。
- **单独核准持续运行。** 即便启动请求经临时脚本提交，父委托也只在本次调用内有效。跨越父调用的执行须由 OIS 另行核准[固定程序修订及依赖](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/reference/code-mode.md#continuous-program)，限定主体、目标与控制代次、可读和可发范围、次数、期限、停止条件及回执去向。仍依赖 RA 逐项审批的动作须取得批准后才能发出。刷新工具、发布新修订、Run 续跑或重送受理回执都不能续权。[工作 Session 如何跟进](runtime.md#continuous-program)

<a id="ra-management"></a>

## 自己的配置和对外管理怎样复用同一份资源

```mermaid
flowchart LR
    A["Agent · 当前 Run"] -->|修改自身定义| S["loom.self"]
    A -->|管理获准目标| O["OIS · 实例授权与路由"]
    O -->|固定来源与受信调用者| M["RA 内嵌 OIC SDK · remote-agent"]
    S --> V["RA 资源管理 · 身份、字段、修订"]
    M -->|定义与配置| V
    M -->|交办、投递与控制| D["RA 收件与运行控制"]
    U["用户 · WebUI / API"] --> V
    F["维护脚本"] -->|单独授权| O
    O --> H["RA 内嵌 OIC SDK · ra-home"]
    H -->|解析 YAML 差异| V
    V --> P[("同一逻辑 HOME · 修订与审计")]
    P -->|采用生效修订| R["Session / Run / ModelCall"]
    D --> R
```

1. **当前 Agent。** RA 从受信的 Run 上下文绑定唯一目标。`loom.self` 在宿主内读写自己的定义。查询当前选择、试算上下文和刷新工具不需要发布自身。自我管理直接使用 RA 的资源校验与提交逻辑。
2. **其他资源。** 部署方只登记允许开放的 [`remote-agent` 成员](../reference/agent-management.md#actions)。OIS 按实例和成员核验实际来源与调用者，RA 按受信委托核验对象、归属和字段。即使管理方和目标在同一套 RA，Agent 也沿实例调用路径管理其他 Agent。查询和配置变更直接回执，不创建会话或触发推理。
3. **工具装配。** RA 按当前身份提供自身操作，获准的管理 Action 使用相同的多选、发现和调用流程。常规对话不加载文件维护入口。RA HOME 文件视图按维护者显式授权单独提供，项目工作区不参与运行配置同步。无需为每个 Agent 部署 OIC 或重复登记管理实例。
4. **身份与一致性。** OI 传递原请求及受信主体，RA 根据部署、归属和资源 ID 判断是否为自身。不同副本共享同一逻辑来源与处理状态。按[统一写入规则](../reference/agent-management.md#revisions)提交变更和通知，回执丢失时沿原请求查询或重投。共享配置只提交一次，无需在工具、文件和 Pod 间复制。

[接入与验收](../goals/agent-management.md) · [文件写入冲突](../reference/home.md#ra-home) · [登记与撤销](#registration)

<a id="inbound"></a>

## 接收一次外部交办

示例中 OIS 将 `one.call_agent` 固定到 `(ra-main, remote-agent, call_agent)`。`ra-main` 是 OIS 的逻辑通道，绑定已配对的 Core 端点 `ra-a`。RA 在该入口绑定 One Agent，调用方只传内容与可选的场合标识。若另行发布受限动态入口，调用方须显式传入获准的 `agent_id`。两种入口均不接受 `session_id`，向已知会话发消息使用 `send_message`。下例为固定入口。

```json
{
  "content": "微信群里出现了启动报错",
  "occasion_key": ["wechat", "a1", "group", "g1"]
}
```

```mermaid
sequenceDiagram
    participant W as 规则 App 与独立 OIC
    participant O as OIS 与 Core
    participant A as RA Core 与 OIC SDK
    participant I as RA 入口与 Inbox
    participant S as Session 与 Run
    W->>O: WS 请求调用 one.call_agent
    O->>O: 核验主体与固定来源，关联上下游请求
    O->>A: Redis 命令交付到 ra-a
    A->>I: 交给获准的入口
    I->>I: 复核、去重，提交 Delivery 和待发回执
    par 完成入口调用
        I-->>A: 已可靠收件
        A-->>O: Redis 定向回执
        O-->>W: WS 返回原请求
    and 推进内部工作
        I->>S: 按收件策略接续或新建工作
    end
```

1. 微信事实可以同时触发 Today Use 已有的 Action 和独立规则 App。规则命中后经 OIC 调用[已发布的入口](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/reference/ois-access.md#ra-entry)。OIS 保留实际调用主体、原请求、稳定决定标识及获准来源引用。普通事实、目录变化和工具回执均不自行触发新交办。
2. RA 按可信来源及入口绑定核实租户、目标、材料可见范围与回复依据。调用正文不能指定私有 Session 或覆盖身份。`occasion_key` 只帮助辨认场合。需要追溯来源时，幂等登记获准的来源材料及其引用，无需把全部群消息复制进 RA。
3. Core 按请求去重。对于同一规则决定的重复提交，RA 再按可信来源、稳定 `decision_id` 和目标范围去重，同键异参拒绝。原子保存收件记录、Delivery、后续可恢复待办和待发回执。**本例的成功条件是已可靠收件**，无需等待模型或 Run 结束。交付最终答复的对象与权限由 RA 另行核验。
4. [现行 `call_agent` 收件](../../../src/store/native.rs)按所有者、通信域、来源、服务主体、入口、绑定、目标 Agent 与可信调用者信息隔离，`oi_occasions` 在此范围内按 `occasion_key` 保存私有 Session 映射。省略场合时用该范围的默认键。`send_message` 另按权限定位已有 Session。两条路径都在受理事务内核对运行状态，有可补充的 Run 时交给 `add_input`，否则用 `start_run`。

**与 Chat 和 One 的分工。** Chat 维护消息、参与关系与获准的通知，接入方决定是否交办到 RA。Scope、消息作者和 RA 私有 Session 各有独立身份。同一条消息的重投不能制造第二次交办，回复目标与代表权按发送时的授权复核。[Chat 目标契约](https://github.com/wyw-ai/loom-chat/blob/main/docs/spec/README.md#identity)

<a id="one-handoff"></a>

### One 按原事项接手（目标，待联验）

1. [规则引擎交办](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/reference/rule-engine.md#handoff)只给固定入口传 `content, occasion_key?`。稳定决定 `decision_id`、原安排 `purpose_ref` 和获准依据 `source_ref` 随受信调用传递。RA 按[调用身份](#actor-identity)核实来源、服务主体、实际调用者及适用委托。消息作者、最初发起人和模型填写的引用均不能代替授权。
2. 在同一受信来源、服务主体、入口与目标、实际调用者和被代表方的范围内，按 `decision_id` 查原收件。接手 Host 须能证明同一逻辑主体和当前执行权。换 Host、RA 副本或传输请求不产生新决定，保留各次执行端供追溯。先复核授权，同键换目的、依据或业务参数拒绝。无法确认交接时保留待核，不另行投递或泄露原回执。
3. **One 持有原问题、等待与 Matter 的关联。** RA 核实引用、当前修订和有效交接，将唯一 Delivery 交给现任承办 Session。重建 Session 不重投。答复和到点复查由 One 按等待键与修订原子认领，迟到的新证据仍归原事，已失效的等待不恢复。只有未归类的获准新来信才交空闲 Matter 接待，场合键不能覆盖可信归属。已指定目标的输入可用 [Matter 接口静默入队、领取与转交](../reference/event-catalog.md#one-inbox)。

**持续参与中的协作。** One 在原 Matter 决定谁接手、何时需要商量和怎样调整行动意图。工作 Agent 沿原 Loom 消息发回进度、建议或问题，经授权只附需要的现场引用。原 Run 活跃时，按授权补充输入或控制动作。原 Run 已结束时，回报可以只供查阅，有新交办才在承办 Session 开后续 Run。旧答复只作为相应修订的记录。RA 不解释“积极探索”“准备收尾”等意图的业务含义。涉及设备的派发按[持续参与约定](runtime.md#continuous-session)核对。

**把经验用于事件判断。** 经授权的作者可以把稳定的判断方法写成已测试的 [Code Mode 程序](#code-mode)，供 [OI 规则引擎](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/reference/rule-engine.md)按固定修订消费事件。程序只按规则契约提出处理建议。规则引擎按获准订阅和允许的去向正式投递。需要 Agent 判断时再经原入口交办。程序不能凭作者的 Session 获得设备控制权或恢复已暂停的动作。

## 共用 Core 时的兼容边界

- **本地与跨部署分离。** RA 内部仍可用 SQLite 或私有 Redis 按事件 ID 分发。跨部署按[统一事件协议](https://github.com/wyw-ai/loom-core/blob/main/docs/spec/protocol.md)发送获准正文或可读取的引用，不能直接写入旧 `runtime` 流。WebUI 的单 Run SSE 继续展示输出。对外事实订阅只发布获准投影，私有回执只回原请求。
- **保留原运行记录。** 升级旧 HOME 时保留事件 ID、`runtime` 与插件订阅身份、已消费及未确认项、待发记录。Dispatch 的历史位置和发件箱发布顺序分别接续。现有 Lua 插件沿用原包、注册名、设置和调用约定。
- **区分接入能力。** 支持普通 Action 的 OIS 未必支持受限委托。发现执行器时单独核实相关能力。跨 OIS 返回结果还需来源共享授权。[多凭据与执行器配置](../../../deploy/README.md#一个-ois-上有多组消费凭据)

[可发布的管理 Action](../reference/agent-management.md#actions)按入口分别开放，默认不发布全部 Agent 或任意 Session 访问权。收件回执不等待最终答复。[跨仓验收](../goals/project.md#oi-interop)

### 官方 Chat 插件

[参与和接管](../reference/chat.md)由插件连接受信 Chat 网关，沿 OIS 订阅可见事件。订阅和补读在后台进行，模型不能选择接收身份。Chat 保存可见范围，插件按接收者与 Scope 合并同步通知，依可读历史逐条交给 [Matter 接待](../reference/matter-routing.md)。宿主在同一事务内登记原始输入、投递到当前承办 Session 并推进进度。只给派生工具开放当前身份的 Chat 动作，不把网关管理权限加入模型工具目录。
