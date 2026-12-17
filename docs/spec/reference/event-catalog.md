# Remote Agent 事件目录与监听契约

现行契约以本仓库的实际写入点与消费者为准。末尾列出 One 收件和授权订阅的实现边界。本文使用 `字段?:类型` 表示键可省略，`类型|null` 表示键可取空值，其余字段必有。ID 都是不透明字符串。表内 `json` 可为任意 JSON 值。

## 一条 Event 的三种表示

本节描述 RA 部署内的 Event。跨部署采用 [OIC SDK 与 Core 双向接入](../architecture/oi-integration.md)的接入契约，携带获准的正文或可读引用。外部命令和私有回执须经 RA 验证与关联，再由宿主记录本地事实。

| 位置 | 结构和约束 |
| --- | --- |
| 生产者请求 | `POST /api/events` 接收一个 JSON 对象。外部来源可写 `source?:string`、`type?:string`、`source_event_id?:string` 及来源约定的字段。仅有 `{"content":"你好"}` 也合法。要让按类型订阅的模块收到，生产者必须填写双方约定的非空类型。 |
| 持久记录及查询 | 宿主在原对象顶层写入 `id:string`、`event_id:string`（同一 ID）、`owner:string`（可信租户）、`created_at:integer`（Unix UTC 秒，入库时间）。`GET /api/events/{event_id}` 在调用者的 owner 下读回对象。宿主内生事件另有 `source:"loom"`、`type:string`，下表的业务字段也位于顶层。调用方定义的 `payload` 如存在则保持原层级。 |
| 运输和消费 | Redis Streams 的一条记录只有 `event_id:string`，Stream 条目的 ID 用作该组的传输回执。本地总线从 SQLite outbox 按组领取待办，使用组内序号和租约确认。两种传输均先按事件 ID 回库读权威 Event，再过滤和消费。 |

发布 API 允许来源身份绑定自己的 `source`。普通用户请求写入 `source:"user"`。来源省略时须区分存储和幂等查找，后者按 `source`、`source_id`、默认 `user` 顺序取值。幂等范围为 owner 和有效来源；优先用 HTTP `Idempotency-Key`，否则用 `source_event_id`。同键同请求返回原 Event，同键异参冲突。公开入口拒绝 `source:"loom"`、`agent.system_prompt_updated`、`agent.revision_applied` 及 `run.`、`tool.`、`model.`、`delivery.`、`goal.`、`approval.`、`wakeup.` 名称空间；消费者应一并核对可信来源与类型。外部上报工具结果另走已授权的 `POST /api/tool-calls/{id}/results`，由宿主签发终态事实。[发布入口](../../../src/api.rs) · [持久化、去重与 outbox](../../../src/store.rs) · [Redis 运输](../../../src/bus.rs)

例如外部报告经过宿主写入后，消费者可以读到以下原记录。示例 ID 为缩写。

```json
{
  "id": "evt_1", "event_id": "evt_1", "owner": "team", "created_at": 1796716800,
  "source": "ci", "type": "build.finished", "source_event_id": "build-74:final",
  "content": "构建完成", "payload": {"build_id": "74"}
}
```

此时 Redis 中的字段是 `{"event_id":"evt_1"}`。此例的 `build.finished` 为来源自定义类型。写入只登记事实。需要创建 Run 时，调用方另行用稳定幂等键向 `POST /api/events/{event_id}/deliveries` 提交如 `{"target":{"agent_id":"research"},"action":"start_run"}`。同一事件可有多个目标，每个目标单独交付。

## 宿主目前发布哪些事件

表内列出正常产品写入路径生成的主要类型，均继承上面的持久信封。**同步后续**列说明随原业务事务推进或按记录读取的步骤。只有标明 **runtime 总线消费** 的路径靠事件再次推进 Run。每个有名称的类型都可由授权 Lua 实例显式订阅。

[原生收件](../architecture/oi-integration.md#inbound)中，`call_agent` 记录 `oi.invocation`，保留外部来源、`content`、`occasion_key`、`principal` 和 `source_ref`。`send_message` 定向投递使用下表的 `oi.message`。两者都由已校验的调用路径决定投递权限，公开入口的同名事件不产生这项权限。

| `type` | 生产者和发生时机 | 顶层附加字段 | 必需处理或同步后续 |
| --- | --- | --- | --- |
| `agent.revision_applied` | [更新已有 Agent 修订](../../../src/catalog/management.rs) | `agent_id, revision, previous_revision, source_kind` | 记录修改来源，已绑定的 Run 仍按刷新边界采用。 |
| `session.configuration_updated` | [原生管理入口写入 Session 配置](../../../src/store/native/management/sessions.rs) | `session_id, agent_id, revision, previous_revision, principal, request` | 保留版本和请求依据。 |
| `oi.message` | [定向发送](../../../src/store/native/management/sessions.rs) | `session_id, agent_id, content, principal` | 同事务创建 Delivery。 |
| `run.control` | [会话控制](../../../src/store/delivery.rs) | `session_id, agent_id, run_id, action, reason, source_event_id?` | 保留控制动作及来源，按控制输入投递。 |
| `wakeup.due` | [宿主计时](#wakeup-due) | `wakeup_id, wakeup_key, revision, due_at, separate_run, agent_id, session_id, content` | 宿主已定向投递一次，订阅者按实际状态复核。 |
| `tool.delegated_result` | [委托调用结果归集](../../../src/store/native/delegation.rs) | `run_id, session_id, call_id, parent_id, status` | 关联父调用与子调用的状态。 |
| `agent.system_prompt_updated` | Catalog 激活 Agent 修订，首次建立提示或有效文本变化；旧 HOME 缺提示头时可补记 | `agent_id:string, agent_revision:string, content:string, previous_event_id:string\|null` | Catalog 同事务更新提示头。新 Run 从提示头绑定。当前 Run [刷新指令](agent-management.md#refresh-context)后，实际采用它的 ModelCall 另以 `instruction_event_id` 引用该版本。 |
| `run.system_prompt_updated` | 模型请求组装完毕，本轮有效 system 文本与上一份不同 | `run_id:string, session_id:string, agent_id:string, content:string, base_system_prompt_event_id:string\|null, previous_event_id:string\|null` | ModelCall 同事务引用该 Event。相同文本复用已有 ID。 |
| `delivery.received` | Delivery 服务接受目标和 action | `delivery_id:string, target:object, source_event_id:string`；target 至少含 `agent_id:string` 或 `session_id:string`，来源 ID 指向被投递的 Event | `attach/start_run/add_input/request_cancel` 的受理已在原事务内落实；按 delivery_id 查结果。 |
| `run.started` | `start_run` 建立 Run 并入队 | `run_id:string, session_id:string, delivery_id:string, system_prompt_event_id:string` | Worker 从工作队列领取。含义是已建并排队，实际模型请求另见下项。 |
| `run.input_received` | `add_input` 应用于在途 Run | `run_id:string, session_id:string, delivery_id:string` | 宿主已按该 Run 状态登记输入。 |
| `run.wait_satisfied` | 等待条件就绪，宿主把 Run 放回工作队列 | `run_id:string, session_id:string, waiting_for:string\|string[], version:integer`，等待项引用 ToolCall，version 为入队时 Run 修订 | 供观察续跑；worker 从队列领取。 |
| `model.inference_requested` | 执行器持久化 ModelCall | `run_id:string, session_id:string, call_id:string, system_prompt_event_id?:string, instruction_event_id?:string` | 已登记这次推理尝试，宿主通过既有调用路径请求供应方。工具目录、消息和 tokens 查 ModelCall。 |
| `model.completed`、`model.failed` | 执行器将该 ModelCall 标为终态 | `run_id:string, session_id:string, call_id:string` | 执行器按返回值继续或重试。底层存储助手按终态拼接 `model.{status}`，也能表示 `model.cancelled`；当前模型执行器只写 completed、failed。 |
| `tool.call_requested` | 工具执行器为直接工具或程序子调用创建 ToolCall | `run_id:string, session_id:string, call_id:string` | 工具按已绑定的目录、授权与执行入口派发。工具名、参数、父调用去 ToolCall 读取。此处键名为 `call_id`。 |
| `tool.progress` | 外部工具的非终态回执被接纳 | `run_id:string, session_id:string, tool_call_id:string, status:string, result:json, note_ref?:string` | 进展写入工具历史。回执可用状态为 `accepted/progress/running/pending/waiting`；result 为被接受的非终态回执。 |
| `tool.result_received` | 工具本地结束、带授权的外部终态回执被接纳，或用户答复待处理的 `ask_user` | 同上。status 为 `completed/failed/cancelled`，result 是宿主实际保留的工具结果，可能含多个内容块 | **runtime 总线消费**。按可信来源 loom 和 run_id 找原 Run，在事务内登记当前事件已消费并查齐全部等待项，已就绪才入队。Run 在写等待状态时也检查同一条件，覆盖回执先到。 |
| `tool.approval_decided` | 宿主核验审批人、工具参数及当前状态后保存决定 | `run_id:string, tool_call_id:string, approved:boolean` | 审批事务检查等待条件，允许时可恢复已批准调用；处理者无需从订阅再批准一次。 |
| `run.reply_ready` | 答复内容、目标和 replyq 待发项已持久化 | `run_id:string, session_id:string, reply_id:string` | 通知发送器从 replyq 领取，由目标的实际确认决定交付结果。 |
| `run.completed`、`run.failed` | Run 直接进入终态，或已准备的 Reply 得到明确交付结果 | 两种变体：直接结束 `{run_id:string,session_id:string}`；Reply 结算 `{run_id:string,reply_id:string}` | 经 run_id 查询权威结果及所属 Session。监听器须能接受只带 reply_id 的变体。 |
| `run.cancelled` | control Delivery 成功取消运行，或宿主终态提交路径结束运行 | `run_id:string, session_id:string, delivery_id?:string`，由 control Delivery 产生时必带 delivery_id | 宿主提交终态时撤销执行租约。 |
| `branch.created` | 宿主从父历史创建子 Session | 共有 `parent_session_id:string, session_id:string`。手动入口的 `at:integer` 从 1 起且含指定位置。[内置派生](contracts.md#context-tools)使用 `cut_seq:integer, group:string`。 | 表示子会话已创建，不代表结果就绪、接回或交付。不得把行号当稳定切点。 |
| `dispatch.triggered` | direct 触发未指定原事件，或 schedule 到期 | `dispatch_id:string, due?:integer`，仅 schedule 带 due（Unix UTC 秒） | 调度器使用该 Event 进行当次规则求值；direct 指定原 Event 时复用它。 |
| `dispatch.message` | 正式 Dispatch 求值中的某个目标附带替换消息，该项目投递成功 | `dispatch_id:string, source_event_id:string, content:json`，来源 ID 为触发此求值的 Event | 同事务生成该目标的 Delivery；预演只返回求值结果。 |

例如 CI 作业终态被宿主接纳后，三个 ID 分别指向宿主 Event、ToolCall 和远端作业。下面的 `job_id` 由该工具放入结果；其他工具的 result 可以是字符串、对象、数组或 null。

```json
{
  "id": "evt_receipt", "event_id": "evt_receipt", "owner": "team", "created_at": 1796716842,
  "source": "loom", "type": "tool.result_received",
  "run_id": "run_1", "session_id": "ses_1", "tool_call_id": "tool_call_1",
  "status": "completed", "result": {"job_id":"ci-74","summary":"构建通过"}
}
```

自动保存的大结果可在内容块内带 `note_ref`；顶层 result 本身带该键时，tool Event 也在顶层复制它。外部结果端点强制 Idempotency-Key，核验 tool 绑定的来源、作业及当前状态。工具历史中的 `role:"tool"` 条目引用 Event ID，与总线 Event 各有自己的结构。[Delivery 与 Run](../../../src/store/delivery.rs) · [等待与工具、模型事件](../../../src/store/work.rs) · [系统提示](../../../src/store/prompt.rs) · [审批和分支](../../../src/store/extensions.rs) · [Reply 结算](../../../src/store/replies.rs) · [定时触发](../../../src/dispatch.rs) · [派生消息](../../../src/store/dispatch.rs)

### 派生任务的内部 Event

除已发布的 `branch.created` 外，宿主还直接保存两类 `source="loom"` 的定向 Event。它们沿任务和等待记录推进，不能假定收到同名总线通知就能启动或接管运行。

- [`context.task`](../../../src/store/matter/forks.rs) 将任务、模式、引用及允许的背景作为 `content` 交给子 Session 对应的 Run。
- [`context.joined`](../../../src/store/matter/forks/joins.rs) 带 `join_id, group, parent_event_id, parent_run_id, context_join_gate, matter_id, agent_id, results`。独立会话的 `matter_id` 可为空。各成员记录 `session_id, mode, state, result_ref, result_id`。结果引用仅在目标运行准备输入时核对和展开。等待就绪与原问题已经答复分别判定。

## 谁需要监听

| 模块 | 入口与过滤 | 读到后做什么，怎样恢复 |
| --- | --- | --- |
| 宿主内部 `runtime` | 持久总线组，当前领取各类事件，仅 `source=loom && type=tool.result_received` 参与 Run 等待判定 | `(consumer,event_id)` 与事务内领域结果一起提交，然后 ACK。回执重送可补 ACK，同一等待只推进一次。 |
| 已启用的 Lua 插件实例 | `plugin:subscribe({id,types,source?},handler)`。id 为实例内稳定非空字符串，types 为非空字符串数组，source 为可选精确匹配。只读本 owner 可见的匹配类型 | handler 收 `ctx={plugin_instance:string,owner:string,subscription_id:string,settings:object}` 与完整授权 Event。按 owner、实例、声明 ID 定位订阅；处理积压时复查实例、来源与类型。结果记录 `{event_id:string,plugin_instance:string,subscription_id:string,version:string,result:json}` 可由 `GET /api/plugins/{instance}/subscriptions/{sub}/events/{event}` 查询。Lua 重算允许，持久结果去重。 |
| 配置成 source/event 触发的 Dispatch | 按 owner 和 source 精确匹配、可选 event_type，按 `objects.seq` 向前读取已提交的 Event | 用各 Dispatch 的 event_cursor 记录已求值位置，通过规则产生定向投递意图。游标属于事实查询，与总线消费组、SSE 游标独立。 |
| Run worker、Reply worker、Goal、压缩 | worker 从 workq/replyq 领取。推理循环判断 Goal 和窗口预算，后台压缩使用独立租约，必须压缩时由当前输入构建等待结果。 | 观察到 `run.started` 不应请求再建 Run，看到 `run.reply_ready` 不应自行再发答复。后台摘要完成不会唤醒 Run。本基线中 Goal 续跑、CompactionCall、Session 创建、目录更新均可查相应资源或调用记录，无专用 `goal.*`、`context.compaction_ready`、`session.created`、`plugin.enabled` 总线发布契约。 |
| 对话前端 | 现有 `GET /api/runs/{run_id}/stream` 读取该 Run 的 stream 行 | SSE 帧 `attempt_started/text_delta/attempt_discarded/attempt_finished` 带 `run_id,model_call_id,attempt_id: string`、`provisional:true`，text_delta 另带 `text:string`；帧 ID 为行序号字符串。`run_end` 用 `id:end`，data 只有 `run_id:string,status:completed\|failed\|cancelled`。这是单 Run 的输出流。 |

外部来源自定义类型的业务监听者由相应产品注册。设备事件由 OIS 管理，规则 App 命中后可调用 [RA 的获准入口](../architecture/oi-integration.md#inbound)。RA 自身的事实可按授权对外发布。Chat 使用自己的事件存储和连接管理，通过 Chat 的公开协议交接。[总线](../../../src/bus.rs) · [Lua 声明与消费](../../../src/bus/lua_subscriptions.rs) · [Dispatch 扫描](../../../src/store/dispatch.rs) · [Run SSE](../../../src/api/stream.rs)

<a id="wakeup-due"></a>

## 定时投递事实

**`wakeup.due`** 由 Remote Agent 宿主发布，专供 [`set_wakeup`](contracts.md#wakeups) 的有效修订到期时投递给指定 Session。沿用上面的顶层信封，固定 `source:"loom"`，公开发布入口保留 `wakeup.` 名称空间。[调度程序](../../../src/store/wakeup.rs)读取持久计时记录，在同一个事务中复核修订仍有效、写到期 Event 和待发记录、登记定向 Delivery，再标记该修订已投递。按 `(owner,agent_id,wakeup_key,revision)` 去重。订阅者可观察该事实，宿主拒绝对该 Event 追加第二次 Delivery。事务失败则原记录继续有效，宿主延迟重试。

| 字段 | JSON 类型 | 含义 |
| --- | --- | --- |
| `wakeup_id`、`wakeup_key` | string，各必有 | 持久唤醒资源 ID、调用方在 Agent 范围内设置的稳定 key。 |
| `agent_id`、`session_id` | string，各必有 | 宿主登记时保存的接收 Agent 与目标 Session。 |
| `matter_id` | string，可省略 | 预留给已绑定事项的路由，当前只绑定原 Session。 |
| `revision` | integer，必有，从 1 起 | 本次生效的修订号，等于该次设置回执中的 `revision`。 |
| `separate_run` | boolean，必有 | 仅宿主 HTTP 可启用。为真时，宿主在 Session 空闲后创建仅以此事件为输入的 Run。等待期间不发布到期事件。 |
| `due_at` | string，必有 | 本次生效修订的预约时刻，RFC 3339 UTC，例如 `2026-12-08T13:00:00Z`；实际发布时刻读 created_at。 |
| `content` | string，必有 | 当初登记时获准交给目标的提醒文本，可使用宿主默认文案。接收 Session 醒来后核对最新事项。 |

```json
{
  "id":"evt_due","event_id":"evt_due","owner":"team","created_at":1796734800,
  "source":"loom","type":"wakeup.due","wakeup_id":"wake_9","wakeup_key":"follow-up",
  "agent_id":"research","session_id":"ses_1","revision":2,"separate_run":false,
  "due_at":"2026-12-08T13:00:00Z","content":"检查约定的测试结果"
}
```

Agent 设置、改期、撤销与对应 `tool.result_received` 在同一事务提交。成功回执含 `wakeup_id:string, wakeup_key:string, revision:integer, state:"scheduled"|"cancelled", due_at:string|null, separate_run:boolean, agent_id:string, session_id:string, reason:string`。撤销后的 due_at 为 null。重放时以当前状态为准，已投递的修订返回 `delivered` 和对应的事件、投递、运行标识。HTTP 调用直接读回资源。

<a id="one-inbox"></a>

## 事项收件

[Matter 绑定与收件](contracts.md#matter)支持指定目标的直接来信和转交，按原 Event 和目标 Matter 去重。普通收件静默排队，明确打标时宿主在合法推理边界提交只读查询及匹配回执，领取正文或后继 Run 复用原 Delivery。原生 `call_agent`、`send_message` 仍按[既有收件接口](../architecture/oi-integration.md#inbound)工作。跨系统可信答复关系和受托身份须由接入方核实。[One 的收件和转交设计](https://github.com/wyw-ai/loom-one/blob/main/docs/architecture/session-inbox.md)

## 本期拟新增的授权订阅 SSE

此 SSE 入口仅供外部客户端读取授权视图，与 RA 单 Run 输出流、OIS 原生调用及其定向回执各自独立。官方事件订阅插件消费本宿主已提交的具名 Event。先按订阅 owner、实例、Agent/全局作用域、当前场合与字段授权裁剪，再用绑定的规则修订筛选。订阅启停、更新和删除是配置操作；向外输出的是每条持久命中。外部观察客户端和控制台可各自通过 `GET /api/event-subscriptions/{subscription_id}/stream` 读取自己的授权视图。机器校验以 data 对象为输入。[订阅命中 JSON Schema](subscription-match.v1.schema.json)

| 帧字段 | 类型及定义 |
| --- | --- |
| SSE `event`、`id` | event 固定 `subscription.match`，id 为该订阅专用的不透明续读 cursor（string）。 |
| data.`schema_version` | integer，当前为 1。 |
| data.`subscription_id`、`subscription_revision` | string，各必有。命中的稳定订阅 ID 及求值时使用的配置修订。 |
| data.`match_id`、`event_id`、`event_type` | string，各必有。稳定命中 ID、宿主 Event ID、匹配到的非空原类型。 |
| data.`projection` | object，必有；内容可为空。按当前读取授权返回获准字段，其余键省略。可见字段名和结构依该类型及订阅投影定义。 |

```text
id: cur_19
event: subscription.match
data: {"schema_version":1,"subscription_id":"sub_ops","subscription_revision":"rev_3","match_id":"match_19","event_id":"evt_receipt","event_type":"tool.result_received","projection":{"run_id":"run_1","status":"completed"}}

```

宿主把匹配结果及过滤进度持久化后才 ACK 内部投递。客户端用 `(subscription_id,match_id)` 去重，并与业务处理结果一起提交已处理 cursor。重连以 `Last-Event-ID` 读取该 cursor 之后的数据。多条规则可各自命中同一 Event。建立流前核对身份及授权（HTTP 401/403）；跨订阅的 cursor 返回 400、`code:"invalid_cursor"`。已过保留期返回 410，JSON 体为 `{code:"cursor_expired",subscription_id:string,earliest_available_cursor?:string}`；可选 cursor 标明仍留存的边界。客户端记录缺口并按获准历史补查，不把该边界记作已处理。补发前同样复查当前权限，撤权后停止输出对应受限数据。未配置任何订阅时 Remote Agent 仍可运行。游标重放、读到 SSE、成功发起 Delivery、Run 完成是四种不同的确认。[One 的事件中心设计](https://github.com/wyw-ai/loom-one/blob/main/docs/architecture/event-center.md)
