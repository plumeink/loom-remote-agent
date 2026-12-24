# 对外接口与插件契约

本页保留首版设计中的集成要求和候选接口。运行中的宿主公布 `GET /api/openapi.json`。实现已发布的事件类型、实际字段与后续设计的区别见[事件目录与监听契约](event-catalog.md)。

## 资源管理和事件投递

| 调用方的意图 | 使用的入口 | 结果如何认定 |
| --- | --- | --- |
| 定义或查询 Agent、插件与 OIS 连接 | WebUI 使用 RA 授权接口，按各类资源的权限操作 | 读回已生效修订，另核对 OI 的发布、授权和 Session 选择 |
| 维护同一份 Agent 定义 | 自身用 `loom.self`，跨 Agent 管理使用获准的 `remote-agent` 实例操作。WebUI 使用 RA API，获专门授权时也可使用 [Filesystem · RA HOME](home.md#ra-home) | [管理入口](agent-management.md)复用资源校验，按期望修订写入。版本过期返回冲突，校验失败保留有效定义。 |
| 按模板创建 Agent | 插件可以声明提供的模板 YAML，也可以声明自己消费的 Agent 配置 schema（候选键 `agent_config_schema`）。创建时由宿主按目标插件实例校验配置、工具绑定及调用者权限 | 生效配置随新 Agent 的修订保存，对应实例通过 `ctx.agent_config` 读取自己的配置。插件实例的 Settings 独立管理。[模板与 Agent 修订](home.md#agent-templates) |
| 配置插件 | 统一的 `/api/settings/{plugin}` 资源。宿主负责按插件声明校验配置，并把本次生效值交给插件的 `ctx` | 插件以生效版本工作；应能区分配置已提交与运行侧已应用 |
| 上报、留档或交办 | 上报 Event，再按意图向 Agent 或 Session 定向投递。投递安排支持直接、定时、按条件三种方式，用户可通过 API 配置，也可授权 Agent 管理同一份安排 | 入箱、接收方已处理、Run 已完成是三个可区分的结果。只将资料投给 Session 时可以没有 Run |
| 给运行中的工作补充输入或请求取消 | 通过 Event 投给所属 Session，并关联目标 Run | 收件方核验该 Run 的归属、调用权限及运行状态。调用方按实际处理结果判断是否生效 |
| 使用插件注册的功能 | 插件可开放 REST 服务，也可登记供模型调用的工具。第三方资源可使用自己的路径 | 能力按宿主授予的作用域生效。比如提供任务资源的插件可以在启用后公开任务管理接口 |

投递规则允许使用 Lua 根据本次触发决定是否投、投给谁以及携带什么。用于评审的路径包括 `POST /api/events/{id}/deliveries` 和 `/api/dispatches`。实现时应明确资源所在作用域、可重试操作和已受理工作的查询方式。具体方法和路径见[REST 候选目录](../../goal-shaping/archive/loom-agent/2026-11-23-initial/overview.md#rest-api)。

### Session 继续与停止

`POST /api/sessions/{id}/control` 使用账户 Bearer 和 `Idempotency-Key`。同一 Session、同一键和相同请求返回首次结果。响应包含 `applied`、`run_id` 和 `event_id`，实际生效时还返回 `delivery_id`。

- `{"action":"continue"}` 在空闲 Session 发起一轮新的 Run。可传 `expected_previous_run_id` 指定页面看到的最后一个 Run，显式 `null` 表示当时没有 Run。预期过时返回 409。已有活跃 Run 时，符合预期的请求返回该 Run 和 `applied:false`。
- `{"action":"stop","run_id":"…","reason":"…"}` 停止本 Session 指定的 Run，`reason` 可省略。宿主撤销执行租约、停止后续推理与外发重试。在途外部操作仍可能生效。迟到的回执归原调用，已结束的 Run 保持终态。
- 每次实际生效的动作在同一事务记录 `run.control` 和 Delivery。历史条目的 `role` 为 `control`。模型收到带相同调用 ID 的 `assistant.tool_calls(session_control)` 和 `tool` 回执。宿主保留 `session_control` 这个名称。回执说明按钮已经生效，模型应沿用原授权，从原任务的进展继续。停止本身没有模型调用。
- 手动继续优先使用本 Session 最近一次常规模型请求的已选历史，保留压缩摘要、原生工具参数和回执，加入新到材料与本次控制记录。宿主按当前配置装配系统提示和工具，有自定义上下文选择器时让它从原始材料选择。中止或失败后仍未完成的 Goal 及结果格式可随新 Run 延续。既有工具与原有对外交付不会自动重发。

<a id="host-tools"></a>

## 外部宿主工具

部署者可用 `LOOM_ALLOWED_BUILTINS_JSON` 按账户限制内置工具。例如 `{"one":["set_matter_model","inbox_status","pull_messages"]}` 会从该账户的工具目录、工具集和实际调用中排除未列出的内置工具，包括默认自管理工具和 `events.search`。空数组关闭该账户的全部内置工具。未列出的账户按原授权运行。名单只设上限，Agent 仍需选用对应工具。宿主扩展、OI 服务与独立的运行控制项不在此名单内。

所有执行副本在启动时加载同一份宿主工具目录。可直接用 `LOOM_HOST_TOOLS_JSON` 传入下列 JSON，或用 `LOOM_HOST_TOOLS_FILE` 指向内容相同的 UTF-8 文件。两个环境变量只能设置一个，同时出现即拒绝启动，空值也计入。两者都未设置时，宿主工具目录为空。凭证通过部署环境的 `HOST_API_SECRET` 单独提供。

```json
[{"owner":"qa","url":"http://127.0.0.1:7840/internal/tools","token_env":"HOST_API_SECRET","tools":[
  {"id":"send_main_message","description":"发送已经确认的正文","input_schema":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"],"additionalProperties":false}}
]}]
```

工具较多时，文件可以避开 Windows 的单个环境变量长度限制。只在启动时读取一次，限制 1 MiB。文件须置于部署者控制的本机私有目录，使用 RA HOME 外的绝对路径，禁止放进可由 Agent 修改的工作区。拒绝上级路径、目录、符号链接和多重硬链接。Windows 仅接受固定本地磁盘或内存盘的常规盘符路径，拒绝重解析点、设备名和替代数据流。Unix 路径须由运行账户或 root 持有，不可向组和其他用户开放写权限，带粘滞位的临时父目录除外。建议启动器创建独立的临时目录并以 0600 写文件，等待 RA 就绪后即可清理，下次启动前重新生成。更新注册配置须重启各副本。

只有 owner 相符且显式选择 `tools:[{"tool":"send_main_message"}]` 的 Agent 获得该工具。对模型沿用原函数名编码，如 `send_umain_umessage`。ToolCall 保留公开签名与修订，端点、凭证环境变量名及令牌均不进入目录。目标地址由部署者控制，跨机器使用 HTTPS。接收端须验证 Bearer 凭证、核对本端绑定的主体与用途，并以 ToolCall 标识幂等提交副作用和回执。

对低频工具可在定义中加 `"deferred":true,"toolset":"notes","toolset_description":"阅读与整理笔记"`。同一 Agent 获准的这类工具至多三项时直接展示全部签名。超过三项时，首轮默认展示常用工具和 `search_tools` 中的分组说明。分组模式下 `query` 必填。用 `{"query":"notes"}` 精确选择该组，或用 `{"query":"笔记"}` 跨组查找关键词，可用 `toolset` 限定搜索范围。默认及上限均为每页八项，使用 `offset` 翻页。普通 OI 未开启分组时默认每页五项。返回的宿主成员标明 `direct:true, available:"next_request"`，下一次模型请求即可按返回的 `name` 调用原函数。一个 Run 最多保留最近查出的八个延迟签名，下一 Run 重新开始。

模型在顶层调用 `search_tools`。多步任务优先按 App 名或组名查询一次。若没有单个操作同时命中全部词，可返回[同组相关操作](oi-http-workspaces.md#查询工具)，标记为 `related:true`。模型应核对签名和调用目标。每页还受存储阈值和本批工具结果的传输预算限制。按返回的 `next_offset` 翻页，可避免跳过未交付的签名。单个签名已超限时仍完整保存为 Note。Lua 里用 `tools.search('关键词')`、`tools.describe('名称')` 查看获准的委派目录。目录不包含顶层搜索、刷新和设备安装入口。

当用户明确写出一个工具 ID 时，宿主核对发言人、原话和工具用途后，可在事件的 `host_context.discovery_hint` 中填入该 ID。例如 One 只为本人点名的只读工具提名，用户写“用 obsidian.search_notes 查一次”，首轮即可带上该工具的签名。RA 只接受 Run 首轮单条 `source=user` 输入，要求 `content` 为不超过 16 KiB 的文本，若有对象型 `payload` 则其 `text` 须与原话相同。原话中须唯一完整命中本轮目录里的该 ID，且工具来自宿主、可直接调用、已设为延迟展示并通过当前授权复核。显式提到 `search_tools`、分支、转交、合流、进度或收尾请求均不走此路径。历史消息、工具回执与宿主补充材料不参与匹配。

提名字段不进入模型的宿主快照正文。内部 ID 只用于匹配，模型按[统一调用名](oi-http-workspaces.md#tool-exposure)使用签名，例如 `obsidian_search_notes`。签名只随首个推理请求展示，不写入 Run 的搜索结果或后续 Session。模型自行决定是否调用。执行和恢复时按实际获采纳的模型请求核对延迟工具的原生函数名，派发前仍复核授权和修订。若后面还需要同一工具，照常调用 `search_tools`。

分组只供搜索，不能批量授权宿主工具。搜索核对实际授权和本轮目录，执行时再查。隐藏成员不能通过猜测函数名绕过披露，搜索也不能引入尚未授予的能力。可运行 `python -B tests/acceptance_host_tools.py -v` 检查五十余种工具的筛选、原生调用、跨 Run 清空、小范围委派、撤权与重试。

RA 每次派发都复核有效授权与运行租约，通过 POST 发送 `{owner,agent_id,session_id,run_id,tool_call_id,tool_id,arguments}`。前六项来自运行记录，只有 arguments 由模型填写。请求头 `Idempotency-Key` 等于 `tool_call_id`。成功响应为不超过 1 MiB 的 JSON，顶层 `waiting_for` 保留给运行时。首次 4xx 明确拒绝。连接中断、超时、5xx 和不可用回执沿原调用标识最多尝试三次，未确定结果标记为 `outcome_unknown`。此时先到接收端核实原操作，避免重复产生影响。

<a id="host-context"></a>

### 宿主随工具回执更新状态

输入事件为 `one.*` 或 `context.joined` 且具有对象型 `host_context.data` 时，模型收到标明 `source=host_context` 的 `context_status` 配对记录和单独的事件正文。有真人来信时保留用户原话。[私人回顾](#private-input)则保留其内部来源。来源标记保存在 ModelCall 中。配对记录代表宿主已经完成的查询，不登记为模型主动发起的 ToolCall。

宿主可在 `host_context.data` 中附带有界环境观察，例如候选题名、来源引用、版本与尚未核实的归属。接入方按本次主体、模型、受众及用途控制范围和预算。RA 原样传递这些观察。候选命中不会自动提名工具、授予权限或触发读取。已获准且直接展示的工具可以当轮使用，延迟展示的工具沿用 `search_tools`。`discovery_hint` 保持上文对用户原话的要求。

组装时先定位当前 Run 中最近的 `one.*` 或 `context.joined` 输入，再验证其快照。缺少快照或 `data` 类型不合要求时，本次无状态投影，不能沿用更早的环境或工具更新。普通 RA 补充消息和进度询问不切换宿主输入。新的 Run 或交接后的 Session 需要独立准备观察。模型通过 `sessions_history` 和 `events_search` 回查这些事件时，仅去掉事件顶层的 `host_context`，保留消息正文、业务载荷和实际回执。原始事件和原 ModelCall 仍供获授权方核对。

当本次直接调用的宿主工具有新材料时，接收端可在 HTTP 成功响应中设置 `Loom-Host-Context: 1`，返回以下结构。整个响应仍受 1 MiB 和凭证检查限制。

```json
{"result":{"entries":["使用条款"]},"host_context":{"source":"host","data":{"revision":7,"pending":"使用条款正文尚未读取"}}}
```

- `result` 必填，作为正常工具结果处理。顶层不能含 `waiting_for`。没有该响应头时，整份 JSON 都按普通回执处理，即使正文中含有 `host_context`。
- `host_context.data` 必须为对象。接收端按当前调用身份、用途和受众筛选有来源的材料，提供完整替换快照，可用空对象清除旧资料。宿主负责核实材料的时效和撤回状态。
- RA 仅当本次直接宿主调用对应的最后一条输入具备上述快照时接受更新。状态和回执同事务提交，状态独立保存在原 Run，移除 `discovery_hint`，并由 RA 写入真实的 `source_tool_call_id`。同批直接调用按请求顺序串行结算，取最后一次有效更新的完整快照。普通回执不覆盖状态，每份业务回执都保留。重试沿用同一调用 ID。
- 宿主为只读观察补充旧经历时，自行核实来源、修订、当前用途和受众，保留仍适用的约束与前序线索。无新状态可省略更新。RA 不解析业务字段，不会把不同版本的片段拼接起来。只读查询、待验证的猜想与实际操作分别留在原生调用和结果中。
- 组装新请求前复核工具绑定修订与授权。失效则废止当前投影，恢复授权后仍需新的可信材料，不能回退到初始快照。若同一 Run 收到新的宿主快照，只投影最近一条宿主输入的状态。旧输入原文与历史调用不改写。停止后的迟到回执不推进状态。状态不会写入工具正文、用户原话或后续 Run 的历史投影。

<a id="current-cognition"></a>

#### 当前认知的修订与撤回

宿主可在上述完整状态中提供 `host_context.data.current_cognition`。该对象的 `revision` 为非负整数，`items` 为数组。其余内容由宿主管理。未使用该字段的宿主无需生成空视图。

```json
{"host_context":{"data":{"current_cognition":{"revision":9,"items":[]}}}}
```

同一输入事件内，每次有更改均需递增版本。上例表示第 9 版已无可见条目。重复发送同版同内容可以保留该投影。若完整替换快照省略该字段、结构无效、低于已接收版本或同版内容不同，RA 清除本次认知字段，保留其他合法观察和业务回执。已知的最高合法版本随 Run 一并持久化，清除后只能由更高版恢复。没有 `Loom-Host-Context` 头的普通工具回复不作替换。

版本检查以当前 Run 的宿主输入事件为界。跨事件、Session、角色和受众的权限与修订由宿主重新核实。已获准的状态由宿主主动送达，RA 不轮询，也不向其他 Session 广播。可在[模型请求记录](#host-projection)的 `ctx_snapshot.host_projection.cognition_revision` 核对本次保留的版本，再按 `message_index` 检查具体内容。无有效投影时不记这个版本。事件、工具回执和模型请求足以复核本次投影，不另建文档。

<a id="interpret"></a>

### 无会话解读

Agent 所有者用 `POST /api/agents/{id}/interpret` 提交非空指令 `instruction` 和对象 `input`，分别限 8192 和 65536 个 UTF-8 字节，后者按紧凑 JSON 计。来源令牌不能调用。RA 只请求一次当前默认模型，生成上限取 Agent 配置与 4096 token 的较小值，未配置则为 4096。成功返回 `attempt`、`model`、`usage` 和对象 `output`。该请求不创建 Session 或 Run。[计量与调用编号](../../model-meter.md#无会话的结构化解读)

HTTP 422 只返回固定的 `error` 值。模型因长度停止时为 `interpret_truncated`，报告正常停止但非空 JSON 提前结束时为 `interpret_incomplete_json`，其他 JSON 语法错误为 `interpret_invalid_json`。其他非正常停止、工具调用、缺失正文、正文超过 65536 字节或顶层不是对象时为 `interpret_invalid_output`。即使截断前已有完整对象，也不能取用。请求途中模型变更返回 409，后台并发已满返回 429，上游调用失败返回 502。

例如，宿主发现一批资料的返回值被截断，可保留原处理位置，下一次在自己的调用额度内提交较小的一批。解读不授予写入权限。宿主自行核对原资料版本及业务要求，写入后凭权威回执确认进度。

<a id="host-projection"></a>

### 核对一次模型请求中的材料

读取 `GET /api/runs/{run_id}/model-calls`。有完整宿主投影时，按 `ctx_snapshot.host_projection.message_index` 取当前 ModelCall 的 `messages` 中从零起算的工具回执，解析 `content` 中的 `data`。在那里核对宿主实际提供的候选、版本与证据范围，索引本身不复写正文。`source_event_id` 指向当次宿主输入。`source_tool_call_id` 在初始投影为 `null`，只有工具提交的替换才能指向实际 ToolCall。输入事件自带的同名顶层字段不能指定该来源。

这个位置按请求裁剪和压缩后的本地原生消息计算。没有投影时不写索引。只读收尾时，供应商可能收到[重新排版的材料](../architecture/runtime.md#evidence-loop)，不能用本地位置直接索引供应商报文。请求入库也不能单独证明供应商收到了内容，应另核实请求状态和尝试结果。

恢复待发请求时重新核对投影和当前输入。配对缺失、内容已变或旧投影失效时拒绝复用。对由工具更新的投影，每次请求尝试前还要复核当前工具授权和绑定修订。退避期间撤权会中止重发，保留已有回执。初始材料的业务权限、内容失效和可否再次用于推理仍由提供方负责。

<a id="private-input"></a>

### 私人输入的来源与发送回执（接入目标）

现有 `input_message` 将事件正文放在 `role=user` 的输入位置。One 的私人回顾事件也经账户侧的 `source=user` 提交。这两个字段只能说明传输方式。识别真实来信还要核对接入方保留的来源、会话和消息绑定。

| 边界 | 接入双方要保证的行为 |
| --- | --- |
| 思考机会与输入 | One 为同一次机会保留稳定的 `source_event_id` 和原始输入。重试沿用原事件和目标 Matter。模型可辨认这是内部回顾。正文不伪造真人发言、收件人、回复对象或待交付请求。自然浮现的旧经历沿 [`host_context.data`](#host-context) 提供获准的来源、观察时间和修订。没有线索时允许空快照。 |
| 同批与交接 | 每条输入按自己的 Event、Delivery 和 Run 归属核实。仅首条使用主 Delivery，其余逐条查[收件记录](#matter)。同批只检查最近一条宿主输入，缺少有效快照时清除旧投影。One 只可提供符合本次用途和受众的材料。私人输入或混合批次不能把终答自动发布到任一对话。 |
| 调用与联系 | RA 用 `tool_call_id` 复核同一次[宿主调用](#host-tools)。跨 Run 或 Session 的同一联系由接入方以稳定请求号关联原操作，按目标和内容核对，换对象或改文必须重新决定。没有真实来信时不填虚构的 `reply_to`。接纳输入、完成推理、发送成功和对方已读分别取证。遇到 `outcome_unknown` 先向执行方核实，不能重建请求绕过去重。 |

<a id="matter"></a>

## Matter 绑定、投递与接续

账户 API 以 `/api/agents/{agent}/matters` 为前缀，所有操作按 owner 和 Agent 隔离，单独的来源令牌无权管理。

| 方法及路径 | 请求和结果 |
| --- | --- |
| POST 根路径 | `{matter_id,title,goal,session_id?}`。可认领当前 Session，省略时创建。相同参数重试读回当前绑定。一个 Session 同时最多承办一个 Matter。 |
| GET 根路径或 `/{matter_id}` | 查询列表或单个绑定，含 `session_id` 与 `revision`。 |
| POST `/{matter_id}/handoff` | `{expected_revision,session_id?}`。交接双方须无活动 Run。冲突返回 409，成功移交未读队列，已处理的记录留在原 Session。 |
| POST `/{matter_id}/model` | `{expected_revision,model,fallbacks?}`。传路由 ID 或 `null` 恢复继承。共用 Matter 修订，原请求重试读取原回执，冲突返回 409。 |
| POST `/{matter_id}/inbox` | `{event_id,attention?}` 指向账户已创建的外部消息。内部转交另需 `source_session_id,instruction`，可带来源 Session 可见的 `evidence_refs` 事件 ID 列表。 |
| GET `/{matter_id}/inbox?event_id=...` | 读回 `{matter_id,session_id,event_id,delivery_id,seq,marked,state,run_id?}`。同一来源事件和目标只生成一份 Delivery，从 `queued` 变为 `accepted` 后，凭 run_id 查询实际结果。 |

目标空闲时立即接续，忙时先静默登记。执行端每 500 毫秒检查待办，空闲后在同一事务按到达顺序一次接纳至多 32 条，重启和多副本竞争复用原 Delivery。转交须有同一 Agent 来源 Session 的已处理回执，目标只收到转交指令与引用。外部业务的协作消息、答复对象和授权仍由接入方核实。

显式授权的 `start_matter(title,goal,evidence_refs,placement?,event_id?,initial_model?)` 可认领当前 Session，释放原接待场合，或以 `placement=separate` 对原 Event 分出独立事项。初始模型 `{model,fallbacks?}` 随建事保存，当前 Run 保留既有快照。`forward_to_matter(matter_id,event_id,instruction,evidence_refs?,attention?)` 从运行数据确定来源 Session。传 `attention:{}` 即打标，`note` 可选，最多 15 个 Unicode 扩展字素簇和 4096 字节。重复打标保留首次正文与留言。

`set_matter_model(matter_id,model,fallbacks?,expected_revision)` 仅修改本 Agent 的 Matter。显式选用后，当前事项的编号、最新修订、特例和可选路由随上下文提交。选择范围为部署实际路由与管理员设置的 `grants.models` 的交集，未设该项时只可选 Agent 已配置的默认和备选路由。更新返回 `{matter_id,revision,model_override,effective:"next_run"}`。从下次 Run 起按 Matter 特例、Agent 默认、部署默认取第一套明确设置。特例不自动拼入上层备选，`model:null` 成组清除。运行中每次使用特例前复核模型权限。特例整体不可用时，直接启动返回 `409 model_unavailable`，Inbox 登记为 `queued`，原因 `model_unavailable`，恢复后用原记录接续。已运行的 Run 若中途撤权只可尝试原列表内仍获准的路由，无可用路由则记录失败。

`inbox_status` 和 `pull_messages` 接受 `{filter?:"marked"|"all",seqs?:int[],limit?:int,snapshot?:string}`。按筛选结果取最新 N 条，默认 20，按到达顺序返回。安装执行器后通过 `tools.call('pull_messages',{limit=2})` 使用，无执行器时暴露直调。快照绑定账户、事项、Session、修订与队列位置。拉取默认沿用最近状态快照，返回 accepted 序号，全部工具回执配齐后才把正文作为独立用户输入加入。若领取方未进入下一次推理即终止，未交付输入由后继 Run 承接。

有权查询的目标在下一次常规推理前收到一对宿主发起的 `code_exec` 调用与状态回执。只读处理器按本批序号查询，生成的 Lua 仅含宿主序号，标注单独作为数据。一个标记只展示一次，重试使用同一调用 ID。无标记时不注入提醒。验收见[HTTP 和工具链测试](../../../tests/acceptance_matter.py)及[多副本与故障恢复测试](../../../src/store/matter/tests.rs)。

<a id="wakeups"></a>

### Session 一次性唤醒

目标 Session 的账户可通过 `POST /api/sessions/{id}/wakeups` 登记，并用 `GET /api/sessions/{id}/wakeups?key=report` 查当前状态。单独的来源令牌无此权限。运行时从当前 Run 取得身份与目标。请求体不接受外部指定 Agent、Session 或 owner。

Agent 显式绑定 `{"tool":"set_wakeup"}` 后可用下表参数调用宿主工具 `set_wakeup`。到期可能消耗新一轮模型额度，因此标准模板、`loom.daily` 和仅能自管工具的 Agent 均不会自动获权。管理员可在 `grants.tools` 显式授权该工具供 Agent 选用。解绑阻止以该工具发起后续登记，已生效的提醒仍需按原键撤销。

| 操作 | 请求体示例 | 规则 |
| --- | --- | --- |
| 首次预约 | `{"key":"report","at":"2030-03-01T21:00:00+08:00","reason":"核对约定和测试结果"}` | Agent 内稳定键，最多 160 字符。可选提醒正文最多 2048 字符。时刻须为带时区的未来绝对时间，按 UTC 持久化。首个修订为 1。 |
| 改期 | `{"key":"report","at":"2030-03-01T22:00:00+08:00","reason":"改到十点再核对","expected_revision":1}` | 传最新修订和完整新设置。使用同一资源 ID，修订加一。 |
| 撤销 | `{"key":"report","at":null,"expected_revision":2}` | 仅可撤销尚未投递的预约。已交付的事实仍可追溯。 |

宿主按 owner、Agent、键和前置修订核对请求。网络中断后重发相同请求会读回当前状态。若之后发生改期、撤销或投递，另附 `original_receipt` 供核对。旧修订提交不同设置返回 409，先读当前状态再决定。首次绑定的 Session 固定，其他 Session 无法接管此键。

`scheduled` 代表已持久预约，`cancelled` 代表已撤销。worker 或 all 进程按数据库时间扫描，亚秒时间向上取整到秒。到期后宿主投递一次 [`wakeup.due`](event-catalog.md#wakeup-due)，`delivered` 回执提供 `event_id`、`delivery_id`、`run_id`。默认追加到可接收输入的在途 Run，否则在原 Session 发起新 Run。需要等待其他工具、审批或用户答复的 Run 仍受原等待条件约束。Agent 应复核当前约定后再行动，交付是否完成另查实际操作回执。仅登记提醒不产生文档。

宿主通过 HTTP 登记或改期时可额外传 `"separate_run":true`，例如需要按原消息核对权限的延迟答复。每次提交该字段默认值为 `false`，参与重放校验并写入回执。`set_wakeup` 工具不接受此字段。独立唤醒保留原 Session 历史，每个修订单独创建 Run，唯一新增输入是对应的 `wakeup.due`。到期时若 Session 仍有未结束的 Run，宿主保留 `scheduled`，短暂延后再检查。等待期间 `due_at` 和修订保持不变，仍可改期或撤销。

独立 Run 运行期间，其他到期提醒和 Matter 收件等待后续投递，显式 `add_input` 与 `pull_messages` 返回冲突。控制操作仍可取消该 Run。调用方应核对回执、到期事件、目标 Run 的唯一输入和当前授权，再执行对外操作。

## 插件、工具与上下文

Rust 宿主通过 `PluginProvider` 加载和调用扩展，首版使用 `LuaPluginProvider`。官方与第三方插件共用扩展机制。宿主定义每个扩展点的输入、输出和错误，构造本次调用上下文。一个观察结果的插件和一个负责提交本次模型响应的提供方承担不同职责，宿主须能选定谁的返回值驱动 Run。

插件启用时通过统一入口 `plugin:subscribe` 声明事件类型和范围。宿主按实例授权分发，以实例内稳定的订阅 ID 分别记录消费进度，持久保存处理结果及待执行动作后确认消费。单机默认使用 SQLite 本地事件总线，选择 Redis Streams 时插件沿用同一入口。多 Pod 与原生 OIS 接入的依赖见[部署约定](../architecture/oi-integration.md#deployment)。向 Agent 或 Session 定向投递另行登记 EventDelivery，各目标的收件结果与各订阅的消费进度分别查询。[事件分发约定](../architecture/runtime.md#event-distribution) · [中断与重送验收](../goals/v1.md#event-distribution-acceptance)

<a id="builtin-tools"></a>

### RA 内置工具与 OI 执行的边界

模型只按目录中的 `snake_case` 名称调用，例如 `ask_user`、`self_get` 和 `device_apps`。管理接口、工具绑定和授权名单仍使用内部 ID。原生声明和受限委托按[同一规则](oi-http-workspaces.md#tool-exposure)解析名称与目标。

按操作实际管理的对象划分职责。`direct` 和 Code Mode 描述模型怎样发起调用，不能决定调用在哪里执行或扩大权限。

| 操作 | 执行与授权 |
| --- | --- |
| 当前 Agent 的定义、上下文、会话历史、Note 和 Goal | RA 按当前身份和授权提供内置能力。[`loom.self`](agent-management.md#self) 只作用于当前 Agent，维护自身无需连接 OIS。 |
| 管理其他 Agent、指定会话、运行与共享资源 | Agent 使用按需发布的 [`remote-agent` 实例操作](agent-management.md#actions)。WebUI/API 与内置工具复用 RA 的资源校验。插件管理权不附带宿主文件和进程访问权。 |
| `search_tools` 与 [`refresh_context({"scopes":["tools"]})`](oi-http-workspaces.md#refresh-tools) | 前者检索本轮目录，后者按[刷新范围](agent-management.md#refresh-context)工作。只刷新工具时，由 RA 复核当前 Session 已批准的范围并返回刷新结果。刷新成功后原 Run 从下一次 ModelCall 使用新目录。原生工具、搜索和 Code Mode 同步采用新的签名和目标。刷新不能替代配对、选择实例或审批。[在途调用规则](../architecture/runtime.md#run-tool-refresh) |
| 文件工具、Shell、外部 MCP 与模型提交的程序 | RA 按原 ToolCall 记录授权及绑定，经 OI 交给目标实现。即便 `code_exec` 是模型的直接入口，程序仍由 [Code Mode OIApp](../architecture/oi-integration.md#code-mode) 执行。若目标是 RA HOME，文件调用也经过 OIS，由 RA 自己提供受限文件契约。 |

### 首版插件与工具接入约定

| 扩展能力 | 首版契约 |
| --- | --- |
| 推理和输入组装 | 是否发起模型调用、哪些材料进入本轮 message list 是两个独立策略。处理本轮请求时先取得推理决定，再构建输入并使用选定的模型实现 |
| Goal 续跑 | 调用方可在新交办中选择官方 Goal 插件并给出目标和完成条件。插件在交付前可请求原 Run 继续推理，模型核对证据后显式标记目标完成。宿主按 Run 的等待、取消、预算和交付条件执行决定。具体字段和操作名留待接口评审。 |
| 活跃 Goal 的模型输入 | 主模型每次推理都能读到本轮有效的目标和完成条件，使用压缩历史时同样适用。只有 Goal 主动续跑才加入角色为 `user`、来源为 `goal` 的说明；工具回执唤醒时带入对应结果或可回读的引用。消息封装按提供方协议适配，在模型输入和调用记录中标明续跑说明的来源。见[输入组装与留档](../architecture/runtime.md#goal-续跑时模型收到什么)和[压缩规则](../architecture/runtime.md#活跃-goal-与上下文压缩)。 |
| 工具执行 | 获准的 `direct` 成员可原生调用。已装配 [Code Mode](../architecture/oi-integration.md#code-mode) 时也可按委托范围调用，复核相同的逻辑身份与授权。无可用执行器时不提供 `code_exec`，仍可使用获准的内置工具。 |
| 工具集 | Agent 绑定获准的 Toolset。宿主按成员授权、去重并绑定版本。修改集合或下线连接后，在途调用仍按原绑定关联回执。[来源、配置与派发](tool-sources.md) |
| 外部操作恢复 | 工具适配器声明首次受理回执丢失后，外部服务支持哪些查询或幂等重试方式。宿主对原生和 Code Mode 调用使用同一套[恢复规则](#外部工具的恢复能力)。 |
| 自定义 Lua | 独立及随包 Lua 工具按来源登记处理函数。旧直连 MCP 示例仅供[历史回归](tool-sources.md)。 |
| OI 实例接入（目标，待实现） | 管理、项目执行和独立实例分别核权。Agent 和 Session 按[同一份选择](oi-http-workspaces.md#app-selection)装配操作。工作区标准成员按操作名调用，如 `read_file`，默认支持 direct 与 Code Mode。扩展成员和普通实例按 App 与操作名组成工具名，如 `browser_navigate`，默认搜索后在 Code Mode 调用。多个候选时用 `target` 选定目标。[装配与去重](oi-http-workspaces.md#tool-exposure) · [目标与验收](../goals/oi-http-workspaces.md) |
| 系统指令 | Run 受理时绑定 Agent 的所有者指令和自写指令，显式[刷新](agent-management.md#refresh-context)后从下一次模型调用采用变更。工具、工具集及其他插件可注册、刷新、撤出 section，后续每次模型调用前核对 section 的变化 |
| 压缩和历史切点 | 压缩保留对所覆盖历史的追溯。派生子 Session 可引用原 Event。父 Run 中已经派发的工具及其迟到结果仍按原调用关联 |

Code Mode 的 Lua 执行环境由 OI 提供。压缩设计可对照[归档中的压缩流程](../../goal-shaping/archive/loom-agent/2026-11-23-initial/design.md#context-compaction)。

<a id="context-tools"></a>

### 内置上下文操作（目标契约）

普通 RA Agent 在许可内可直接使用以下入口，无需 One、新插件或 OIApp。操作名和参数说明目标语义，当前接口以运行实例为准。已有[手动派生入口](../../../src/store/extensions.rs)的 `at` 从 1 起且包含该位置。该行号与稳定历史切点不同，历史 `branch.created` 记录仍按[原事件目录](event-catalog.md)解读。

| 操作 | 模型表达的意图 | 宿主核对与返回 |
| --- | --- | --- |
| `context_fork` | `branches` 各项给名称、`simulate` 或 `inspect` 和任务，可附 `refs`。可用 `wait_for_results=true` 同时登记等待。 | 根据真实 Run 确定所有者、Agent、当前 Session、事项与代数、调用键、预算、切点和返回地址。返回组、子 Session ID、切点和受理状态。 |
| `context_join` | 指定 `group`，可按 `child_session_ids` 选该组子集，设 RFC 3339 格式的 `until`。可用 `action=cancel` 取消未准备好结果的等待。 | 默认整组，等待有期限。逐项验证归属与去向，冲突则整批拒绝。取消运行仍走既有停止入口。 |

[本仓内置描述与派生路径](../../../src/store/matter/forks.rs)将 `inspect` 限在获准的本地 `sessions_history` 读取，历史前缀按条目物化。外部调查读取、长历史分段复用和跨权限重建须按目标另验。等待与结果记录见[接回路径](../../../src/store/matter/forks/joins.rs)。

`accepted` 只确认受理，`waiting` 表明等待已持久登记，`ready` 才能读取结果。原操作重试沿用请求键与规范化参数。`stale_head` 时旧执行者退出，`scope_denied` 时缩小范围，`budget_exhausted` 时回到原会话，`idempotency_conflict` 时核对原请求。禁止换键盲重试。模型不得指定任意父会话、行号、接收者或凭据。[执行与恢复](../architecture/runtime.md#context-branch)

<a id="notes"></a>

### Note 的检索、读取与历史回看

一篇 Note 属于一个 Session，单机保存为 `LOOM_HOME/artifacts/notes/<session-id>/<note-id>.md`。Markdown 文件的 YAML 头包含简短描述 `description`、创建时间 `created_at` 和正文行数 `line_count`，结束分隔符后的内容为正文。调用方持有稳定的 `note_ref`。多 Pod 目标要求各副本通过该引用按原权限检索和读取，调用方无需知道文件名、宿主路径或写入副本。[HOME 目录约定](home.md#notes-storage)

| 工具 | 调用契约 |
| --- | --- |
| `write_note(description, body)` | 在当前 Session 新建一篇 Note，描述必填，正文完整保存，成功后返回 `note_ref`。 |
| `search_notes(keyword?, cursor?, limit?)` | 在当前 Session 可见且有权读取的 Note 中分页检索。省略关键词或传空串时按 `created_at` 从新到旧列出。传入关键词时，仅对 `description` 做区分大小写的字面子串匹配（`grep -F`），命中项沿用相同排序。返回引用、描述、创建时间和正文总行数。总行数在保存时统计并写入文件头，列出 Note 只需读取文件头。 |
| `read_note(note_ref, start_line?, limit?, grep?, cursor?, end_line?, full?)` | 读取一篇 Note 的正文。默认取一页，指定 `grep` 时定位命中片段，提供 `full: true` 或 `end_line` 时精确读取。正文行号从 1 开始，YAML 头和两个分隔符均不占行号。 |

| 读取方式 | 范围与返回 |
| --- | --- |
| 分页阅读 | `start_line` 指定首行，省略时从第 1 行起。正整数 `limit` 限制每页行数，默认 100。每页 `body` 的 UTF-8 大小还受 8 KiB 和宿主读取预算中较小者约束。到达字节上限时可以在一行内部按完整 UTF-8 字符切页，顺序拼接返回的正文可还原原文。 |
| 正文检索 | `grep` 指定区分大小写的单行字面文本，关键词最多 512 个 UTF-8 字节且须能放入本页。宿主从 `start_line` 起扫描正文，按出现顺序返回 `matches`。此时 `limit` 表示最大命中数，默认 10，每页最多 100 个命中。每个非重叠命中返回所在正文行 `line`、行内 UTF-8 字节列 `column_bytes`（均从 1 起）及命中附近的 `snippet`。单行内可以有多个命中，超长行也只返回附近文本。一页片段共用同一字节预算。没有命中时返回空列表。 |
| 续页 | 阅读和检索均返回 `truncated` 与 `next_cursor`。有下一页时仅传原 `note_ref` 和不透明的 `cursor`，沿用原模式、关键词及页大小。结束时 `truncated` 为 `false`，`next_cursor` 为 `null`。共享同一 HOME 的新 worker 可以继续读取；每次调用仍检查调用方对该 Note 的访问权。 |
| 精确读取 | `full: true` 读取全文；`end_line` 配合可选的 `start_line` 读取首尾均包含的完整行区间，省略起始行时从第 1 行起。这两种请求各自独立，均受宿主 `LOOM_NOTE_READ_BUDGET` 约束（默认 64 KiB）。超限时返回 `over_budget: true`、`body: null`、`size_bytes`、正文 `line_count` 及 `next_cursor`，调用方可用该游标改为分页读取。 |

在 Lua 里，`read_note` 的 `full=true` 只能和 `note_ref` 一起使用。收到 `over_budget=true` 时用游标分页，或传入原始引用和 `grep`，从 `matches[i].snippet` 读取命中。先用 `type` 检查返回值，JSON 的空值在 Lua 中可能是真值。引用必须精确匹配，拼错时可用 `search_notes` 找回。

当 OI 子调用经 RA 返回且原始 JSON 已保存为 Note 时，RA 只向有结果共享权限和 `read_note` 权限的委派程序提供本次调用自身的 `structuredContent` 对象，原始大小上限为 64 KiB 与宿主读取预算中的较小值。按 Session、子调用和内容块核对来源。Lua 可以直接筛选字段再返回。超出上限或无法取回时保留原引用，不重跑子调用。原回执及模型上下文的预算保持不变。

自动保存按工具结果的内容块处理。宿主接纳超出存储阈值的文本结果时，流式保存完整正文，取工具名、作业号和状态等已知信息生成可检索的描述。分块返回的结果保持原有顺序和类型，图片、二进制附件沿用已有产物读取入口。若上游只交付了部分日志，描述及预览应标明已留存的范围。正文可读后，宿主在提交原 ToolCall 结果时一并固定内容块与 `note_ref` 的关联，并登记待发布的结果 Event。相同回执重投或换 worker 恢复时复用该引用。自动保存属于接收结果的步骤，无需模型另调 `write_note`。

**从历史回看。** 上层可从 `GET /api/sessions/{id}/context/items` 找到原始消息或工具回执，也可通过 `GET /api/events` 找到结果 Event 后用 `GET /api/events/{event_id}` 打开。短原文可内联。已自动写入 Note 的结果在两个入口都能沿同一 ToolCall 和内容块取到状态、预览和同一 `note_ref`。调用详情仍可提供授权下载。宿主在每次查询和回读时核验权限，分支继承引用后同样适用。保留期内，该引用始终读回已接纳的那份原文。压缩历史、裁剪预览、同名笔记或再次推理均不改写它。

**模型本轮看到的内容。** `context.build` 按本轮预算选择全文或预览，`ModelCall` 记录实际采用的表示。这与按字节决定是否写 Note 分别判断。模型可从 `note_ref` 分页阅读，或通过 `grep` 直接定位需要的正文。宿主扫描的原文保留在存储中，模型本次收到所请求的页面、命中片段或精确读取结果。读取结果不会再次触发自动写 Note。[大结果的接纳与回读](../../goal-shaping/archive/loom-agent/2026-11-23-initial/tools.md#large-tool-results)

### 输入框推荐

输入框推荐由可选 Lua 插件提供，沿用插件 Settings 启停。聊天应用展示一条已交付的回复、输入框仍为空时，可以按需请求一句后续消息。调用方从已展示的回复取得回复标识与会话版本。批处理等无需草稿的客户端可跳过此步骤。

候选入口为 `POST /api/sessions/{session_id}/suggestions`。以下请求基于会话版本 `v18` 中已展示的回复 `r42`。

```json
{"after_reply_id":"r42","expected_version":"v18"}
```

服务端核对调用者使用推荐额度和读取回复的权限，确认该回复属于指定 Session 且与预期版本匹配。Session 受理新用户消息后，先前的版本即已过期。下例中，响应带回实际取材的版本和一条候选文本。

```json
{"based_on_version":"v18","suggestion":"把刚才这个提交推到 origin/main 吧。"}
```

没有合适的下一句时，`suggestion` 为 `null`。请求已过期或权限已撤销时，服务端不返回旧候选文本。响应到达客户端时，只有原会话、回复和版本仍匹配且输入框仍为空才展示。用户切换会话、关闭推荐或发送消息时，客户端立即作废相关的在途请求与已展示推荐，防止输入框在发送后清空时又出现旧建议。

采纳只将文本填入可编辑草稿。用户点击发送时，上层才把最终文本通过现有 Event 和定向投递入口发送。推荐请求、展示或采纳都不产生 EventDelivery。宿主的权限和执行约束见[只读采样](../architecture/runtime.md#输入框推荐的只读采样)，竞态验收见[输入框推荐](../goals/v1.md#输入框推荐)。

### 外部工具的恢复能力

派发可能产生外部副作用的调用前，宿主在原 ToolCall 下持久保存目标服务、作用域、原参数或可还原的引用。服务支持调用方提供稳定键时，宿主先保存键，再随首次请求发送。适配器说明该键支持查询、幂等提交或两者兼有。支持幂等提交时，还需声明服务保证去重的范围和有效期。仅在 Loom 内部记录的调用 ID 无法让外部服务识别重复提交。

| 恢复时掌握的依据 | 宿主可执行的动作 |
| --- | --- |
| 已保存作业号，服务支持按号查询 | 用原作业号查询进度或结果。 |
| 首个受理回执丢失，服务支持按首次请求携带的稳定键查询 | 用原键查询，找回作业号或结果后关联到原 ToolCall。若作业可能尚未出现在查询结果中，保留“结果待核实”，稍后仍按原键查询。 |
| 无法按键查询，但服务保证同键重提可取回原受理结果 | 仅在去重仍有效时，向同一服务、在同一作用域内用原键和原参数重提，取得原作业号或结果。 |
| 只有作业号能查，而作业号未知，或现有依据已不足以安全恢复 | 保留“结果待核实”，停止自动重提这次操作。可等待能关联到原调用的迟到回执，或由人核实后决定。 |

## 模型与交付

收尾请求的 `reason` 为 `round_limit_summary`，工具和执行目录均为空。DeepSeek 和启用 `replay_reasoning` 的路线仅在发送收尾请求时将历史工具批次表示为只读证据，本地 ModelCall 保留配对记录。正文出现 DSML 工具标记时，任何轮次都拒绝整次响应，绝不从正文提取动作。收尾时返回结构化工具请求也按协议错误丢弃。两类错误共用同一 ModelCall 的重试预算，最多修正一次。修正时明确返回格式，不重放被拒正文。拒绝证据和用量见 `protocol_errors` 与 `rejected_usage`。收尾仍无可接受的回复时，Run 标记 `failed` 并记录 `stop_reason="no valid final response"` 和具体错误，保留已取得的回执，不将中间进度作为成功输出。[批次和收尾](../architecture/runtime.md#evidence-loop)

模型以 `tool_calls` 正常结束，任一函数的参数字符串却无法解析为 JSON 对象时，RA 丢弃整批调用。即便前几个调用合法也不派发。仅当这次响应没有正文、尚未执行本批动作，才可从同一 ModelCall 的现有重试预算中请求一次重新生成。工具目录、上下文和推理配置沿用原请求，错误参数不会送回模型，也不会由宿主补全。拒绝记录、用量和消耗的重试次数与该次流的丢弃同事务保存，接手的 Worker 沿用这个计数。已出现正文、重试预算用尽或再次格式错误时停止。这一机制发生在工具派发前，不能用于重放已提交或结果未知的工具。参见[流式验收](../../../tests/acceptance_stream.py)。

首版包含模型选择、按配置进行故障切换、用户图片实际进入模型，以及按交办方要求校验结构化最终结果。建议用同一个样例贯穿接口评审：用户上传失败截图，交办要求返回指定字段的 JSON，首选模型临时不可用。备选应满足图片和输出约束，运行记录应能说明实际模型、尝试情况和交付结果。最终值的校验针对本次交办；一次中间工具调用自身的返回 schema 单独处理。附件上传形式、可切换的故障类别、重试次数与 schema 校验失败后的处理契约仍待定版。[候选接口与可观察结果](../../goal-shaping/archive/loom-agent/2026-11-23-initial/overview.md#model-io)

## Agent 操作 harness

当前 Agent 操作本身和经 OI 管理 RA 的工具清单、权限及迁移以[管理契约](agent-management.md)为准。日常工具与扩展开发独立组合。

| 能力 | 入口 | 应能演示的行为 |
| --- | --- | --- |
| 日常查询 | `sessions_history()`、`events_search(scope: current_agent_inbox)`、`write_note`、`search_notes`、`read_note` | 从调用上下文绑定身份，回看当前会话历史或直接收件，并按权限使用 [Note](#notes)。 |
| 当前 Agent | `loom.self` | 查看自己，按字段授权调整配置、预览、恢复与刷新。 |
| RA 管理 | `remote-agent` 的获准实例成员 | 按操作和目标独立授权，允许只交办、只查询或开放限定的修改。 |
| 查实例和读指南 | `harness.inspect`、`harness.docs` | 查询可见版本和匹配的扩展指南。查阅文档独立于安装和启用权限。 |
| 开发与验证扩展 | 授权的插件开发工具与实例管理操作 | 提交获准的版本，通过真实调用核对实际执行的插件、版本及结果。旧绑定见[迁移规则](agent-management.md#migration)。 |
| 按需开启工具（候选） | `tool_access.activate`、绑定上的 `activation` | 临时开启只作用于本 Run。`refresh_context({"scopes":["tools"]})` 不开启未选工具集。 |

[模板配置](home.md#agent-templates) · [真实工具调用验收](../goals/v1.md#agent-template-acceptance)

## 完整评审索引

下列八项仅用于追溯[首轮设计评审](../../design-review.md)的职责、候选名称和分工理由。

| 要核对的问题 | 归档入口 |
| --- | --- |
| 每项数据归属谁，哪些概念需要持久记录 | [领域模型](../../goal-shaping/archive/loom-agent/2026-11-23-initial/overview.md#domain-model) |
| REST 资源、方法和候选路径有哪些 | [REST API](../../goal-shaping/archive/loom-agent/2026-11-23-initial/overview.md#rest-api) |
| 哪些能力由官方提供，分包是否已定 | [官方插件](../../goal-shaping/archive/loom-agent/2026-11-23-initial/overview.md#official-plugins) |
| 哪些位置支持注册、增强、替换或订阅 | [扩展点](../../goal-shaping/archive/loom-agent/2026-11-23-initial/overview.md#extension-points) |
| 原生工具、Code Mode 脚本接口和管理工具分别有哪些 | [官方工具](../../goal-shaping/archive/loom-agent/2026-11-23-initial/overview.md#official-tools) |
| 各事件代表什么事实，由谁发布和消费 | [现行字段、消费者与本期新增契约](event-catalog.md)；[早期候选名及用途](../../goal-shaping/archive/loom-agent/2026-11-23-initial/overview.md#official-events)供追溯设计。 |
| 哪个插件订阅什么，为何有些插件由工具或扩展点直接调用 | [插件订阅与原因](../../goal-shaping/archive/loom-agent/2026-11-23-initial/overview.md#plugin-subscriptions) |
| Rust 宿主的哪个逻辑位置处理入箱、等待、模型、工具和最终答复 | [宿主消费位置与原因](../../goal-shaping/archive/loom-agent/2026-11-23-initial/overview.md#host-subscriptions) |
