# Loom Remote Agent

Loom Remote Agent 的项目目标是管理 Agent 和上下文，RA 保留管理自身资源和上下文的内置工具，外部工具和执行环境统一通过 OI 接入。具体设备、应用和工作区的绑定归 OI。[项目目标、职责边界与迁移差距](docs/spec/goals/project.md) · [内嵌 OIC SDK 双向接入 OIS](docs/spec/architecture/oi-integration.md)

服务以 Session 保存连续对话，以 Run 承接一次交办。HTTP 客户端可以创建 Agent、提交消息、查询模型与工具调用，重连后读回原结果。[现行规范](docs/spec/README.md) · [部署与初始化](deploy/README.md) · [跨仓验收](docs/acceptance/core-oi.md)

完整部署见[组合启动与复用已有 OIS](deploy/README.md)，包含 Docker Compose、平台发行脚本和首次登录。跨仓库的 [Core、OI 与 Remote Agent 联验](docs/acceptance/core-oi.md) 覆盖旧 HOME、设备重连、权限、浏览器和多副本接手。

## 本机运行

把 `loom-core` 放在本仓库的同级目录。准备稳定版 Rust 和 C 编译器。本机模式使用内置的 SQLite 事件总线，服务默认监听 `127.0.0.1:7331`，在当前目录的 `.loom` 持久化数据。以下 PowerShell 示例使用当前环境中的 `LOOM_TEST_TOKEN` 和 `DEEPSEEK_API_KEY`。

```powershell
$env:LOOM_AUTH_JSON = @{ ($env:LOOM_TEST_TOKEN) = @{ owner = 'local' } } | ConvertTo-Json -Compress
cargo run --locked
```

### 事件总线与部署

| 部署方式 | 如何配置 |
| --- | --- |
| 单机，本地事件总线 | 新安装直接启动即可。API 和多个 worker 可分进程运行，各进程使用同一个本机 `LOOM_HOME`。显式设置 `LOOM_EVENT_BUS=local` 也可固定使用此模式，已有 Redis 环境变量会被忽略。 |
| 多副本 | 所有副本设置相同的 `LOOM_DATABASE_URL`、`LOOM_NAMESPACE`、Redis 地址和 Stream，以及同一套登录、模型和 OI 配置。不同逻辑部署分配不同的命名空间与 Stream。启动时从共享 PostgreSQL 读取当前资源。 |
| Redis Streams | 设置 `LOOM_EVENT_BUS=redis`，连接 Redis 6.2+。默认地址为 `redis://127.0.0.1:6379/`，可用 `LOOM_REDIS_URL` 和 `LOOM_REDIS_STREAM` 指定地址与 Stream。 |

升级时，如果未设置 `LOOM_EVENT_BUS`，已有的非空 `LOOM_REDIS_URL` 或 `LOOM_REDIS_STREAM` 会继续选择 Redis。曾依赖默认 localhost Redis 且未设过这两个变量的部署，升级前可设置 `LOOM_EVENT_BUS=redis` 保留原行为。通过 `GET /health` 的 `event_bus` 字段查看当前进程选择的后端。切换时统一调整 API 和所有 worker，沿用原 HOME。新选用的总线可能重放历史事件，各订阅按原事件 ID 识别已提交的处理结果。[分发、恢复与切换](docs/spec/architecture/runtime.md#event-distribution)

### 浏览器工作台

启动服务后打开 [WebUI](http://127.0.0.1:7331/webui/)，用上面配置的用户令牌连接即可进入聊天。左上角搜索框旁的「+」用于新建 Agent，可以取名并选择头像。点击 Agent 右侧的「+」即可直接新建会话。点 Agent 名称可以展开或收起会话列表，点会话标题即可继续。手机从左上角打开同一列表。

在管理页打开「OI 连接」，连接 OIS 并按需授权。进入「工作区管理」可按 OIS 和 Host 查看项目、实例、执行 Service 和关联会话。获授管理权后，可在空 Host 上选择环境和已安装的 App 创建工作区，也能调整已有项目、启停或删除。删除保留项目文件和共享包。若只有执行权，仍可选择已发布的工作区。

新连接默认每 5 秒同步一次。新工作区自动进入可选列表，普通 Service 需要单独授权。关闭自动接入后可在「工作区管理」中手动接入新项目。

点击左侧 Agent 名称旁的滑杆按钮或聊天顶部头像，打开「Agent 设置」。可以跨页修改名称、头像、描述、系统提示词、模型与运行轮数、工具绑定、工作区与服务，最后一次保存。只有改动的字段会提交，取消不会修改配置或清空聊天草稿。

在「系统提示词」中，清空自定义内容会明确留空，「恢复默认」会重新使用宿主的默认提示词。所有者可预览历史版本，载入编辑框后仍需保存。在「工具管理」中，可按工具集或单个工具搜索和勾选。「已绑定」显示当前选择，「已生效」显示已保存配置下实际可用的工具。仅绑定工具不会增加授权。

「工作区与服务」也可从会话选择框的「设置 Agent 范围与默认项」直接打开。管理员用「允许」限定该 Agent 的会话可选的工作区和服务。Agent 所有者用「默认」设置新会话自动使用的项目。更改默认项不会改写已有会话，撤销授权会立即限制后续调用。工作区管理权限需要单独授权，并在具体会话中启用。

点击 Agent 右侧的「+」，或在尚无会话时直接发送消息、点击「运行」，都会自动使用该 Agent 的默认项。默认项为空时可直接对话。只有已选项目不可用或读取失败时，才会提示重新选择或重试。

点击聊天输入框下方的工作区与服务即可多选或全部清空。首条消息发出前保存的选择优先于默认项。已有会话的调整默认从下一次运行生效，不影响其他会话或 Agent 默认设置。在途 Run 可调用 [`refresh_context`](docs/spec/reference/agent-management.md#refresh-context) 并指定 `scopes: ["tools"]`，从下次模型请求起使用新的签名和目标。

模型用同一个 `read_file` 读不同项目。调用 `search_tools({"query":"environment"})` 查看可用目标。只有一个明确目标时可以省略 `target`，多个目标时按目录指定，如 `{"target":"desk-a/loom","path":"README.md"}`。同名应用也按[工具名和目标](docs/spec/reference/oi-http-workspaces.md#tool-exposure)区分。同一项目的 Shell、文件和项目 Skill 共享项目根，进程的实际权限由 OI 侧的操作系统账户或容器控制。详见[工作区目标和验收](docs/spec/goals/oi-http-workspaces.md)。

本机随装方式见 [本机工作区](deploy/local-workspace/README.md)。预配置的 RA 使用 `LOOM_OI_LOCAL_URL`、`LOOM_OI_LOCAL_INSTANCE_ID` 和 `LOOM_OI_LOCAL_WORKSPACE_TOKEN` 在启动时连接指定的回环 OIS。多个管理员账号共用一个 RA 时，另设 `LOOM_OI_LOCAL_OWNER` 指定工作区所属账号。令牌只保存在服务器端。RA 本身不启动 Shell，也不直接读写项目目录。

若工作区列表为空，检查 Host 是否在线、执行 Service 是否有可用成员，以及当前账号和 Agent 的授权范围。排查历史单选数据见[迁移说明](docs/spec/reference/oi-http-workspaces.md#legacy-selection)。

新建 Agent 时默认使用线条猫的二次元头像。新建和「Agent 设置 → 基本信息」里都可以从线条猫、线条狗、线条羊和线条狮子中选择，每个形象都有带帽领的二次元头像和纯头像的豆豆眼版本。切换动物会同步预览全身立绘，切换画风只换头像。保存后侧栏、会话和管理总览会显示同一头像。旧头像和未设置头像的 Agent 会固定显示一款新头像，浏览时不会改写配置。

在 HTTPS 或浏览器信任的本机地址，连接时默认勾选「在此设备上保持登录 30 天」。刷新、新开标签页或重启浏览器后可直接打开原会话链接。浏览器用 HttpOnly Cookie 保存随机登录凭据，网页不会把 Bearer 令牌写入本地存储。公共设备上请取消勾选，只在当前页面使用。点击「断开连接」会撤销本浏览器的登录，并同步退出其他使用该登录的标签页。

从左栏选 Agent、新建会话或返回对话。输入框里敲 `/` 可以选操作，敲 `@` 可以查当前 Agent 的工具并插入它的实际调用名。空会话显示这个 Agent 能做的事，例如让已接入主机的 Agent「浏览主机 Skill」。选择示例只填入草稿，按发送才会产生消息。输入框留空时，右下角显示「运行」。已有对话显示「继续运行」，点击即可带上当前会话上下文继续。Run 进行中可以在原地补充、回答或停止。工具过程折在对应轮次下，展开可查参数和回执。

页面由默认启用的官方 `webui` 插件提供。管理员可以通过 `PATCH /api/plugins/webui` 设置 `{"enabled":false}` 关闭页面入口，已有会话仍保存在服务端。

左下角的齿轮打开管理页。总览展示当前账号的运行状态和最近会话，管理导航按身份提供 Agent、插件、工具和调度入口。打开管理页后，可随时回到原会话继续编辑草稿或查看回复。「搜索」（Ctrl K，macOS 上为 ⌘ K）可跳到资源、会话或 OI 接入。官方 WebUI 的插件版本对应入口与资源清单。仅修改已有前端资源内容时随镜像发布，不变更插件版本。变更插件契约时按[发布规则](docs/spec/goals/webui.md#webui-release)显式切换。

[Agent 管理](docs/spec/goals/agent-management.md)默认允许新建的 Agent 查看自身配置，所有者可按字段允许它修改。在资源详情点「与 Agent 讨论」，从有相应权限的 Agent 中选择，确认草稿后再发送。管理其他 Agent 需要单独获授 OI Service 的相应操作。[自我管理与 OI 管理契约](docs/spec/reference/agent-management.md)

当前对话的一轮回复完成后，如果输入框为空且没有待发图片，WebUI 会自动请求一次下一句推荐。灰色占位文字只作提示，按 Tab 或点「采纳」可填入草稿，编辑后再发送。按 Esc 或直接打字即可忽略。已有草稿、运行失败或取消时跳过，打开历史会话不会补跑。需要时仍可点「推荐」手动生成。

一次自动推荐只调用一次模型，取最近最多 6 条可见对话文本，每条最多 1,024 个字符。同一身份在多个标签页看到同一轮结束时，服务端只采样一次。推荐用量单独计入会话。

工具可以贡献与自己相关的输入建议。在独立工具编辑器中填写建议标题和正文，或在工具定义里声明如下字段。网页从 Agent 的生效工具目录取建议；点击时复核当前授权。这个静态入口与基于上文生成的「推荐」共用草稿框。

```yaml
webui:
  suggestion:
    label: 查构建
    prompt: 请检查本次构建，列出失败步骤和对应日志。
```

Lua 插件在 `loom.register_tool({...})` 的同一张工具声明表中设置 `webui = {suggestion = {label = "查构建", prompt = "请检查本次构建。"}}` 即可。空会话优先展示六条建议，输入 `/` 可以按名称检索其余建议。

聊天输入框下方的会话统计显示累计 token、输出速度、自动压缩和缓存命中率。点开可看输入与输出拆分、缓存命中与未命中的输入 token，以及最近一次组装的上下文距离压缩阈值还有多远。回复旁标有该 Run 的 token 和总耗时。工具等待、审批和交付等待计入 Run 的总耗时。

客户端可分别读取 `GET /api/sessions/{id}/usage` 和 `GET /api/runs/{id}/usage`。会话统计计入模型续跑、自动压缩和输入框推荐采样。推荐单独列出；同一回复的推荐采样不会改变这次 Run 的用量。供应商没有回传完整计数、或旧模型调用缺少计时字段时，页面标明可用范围。

### 接入 Loom OI

原生配对后，HTTP 用于发现、配对和目录。工具调用和工作区管理通过内嵌 OIC SDK 与 Core 的定向命令和回执传输。尚未建立原生绑定时的 HTTP 路径见[调用边界](docs/spec/architecture/oi-integration.md)。已发出的原生请求不会因超时改走 HTTP。需要运行 Lua 程序时，在获准的 OIC 上部署 Code Mode，执行器的权限、Service 清单和宿主内置工具分别控制。已有直连 MCP 工具需要通过 OIS Service 接入。

管理员登录后，工作台会查找 **RA 所在机器** 的 OIS，发现后点「一键连接」。其他地址从「OI 连接 → 连接 Loom OI」输入 URL。公开的 Service 可以直接发现。受保护的 Service 由 OIS 管理员在 OIS 授权页核对验证码、选择范围。连接完成后，点普通 Service 的「连接到 Agent」绑定工具集。旧连接沿用原配置。自定义本机端口可为 RA 设置 `LOOM_OI_LOCAL_URL`。[连接、发现及授权接口](docs/spec/reference/oi-http-workspaces.md#首次接入与多个-ois)

### 通过 API 发送消息

从另一个终端用同一 `LOOM_TEST_TOKEN` 调用服务。

```powershell
$headers = @{Authorization = "Bearer $env:LOOM_TEST_TOKEN"}
$api = 'http://127.0.0.1:7331/api'
Invoke-RestMethod "$api/agents" -Method Post -Headers $headers -ContentType application/json -Body '{"id":"assistant","template":"standard","model":"deepseek-flash"}'
$session = Invoke-RestMethod "$api/sessions" -Method Post -Headers $headers -ContentType application/json -Body '{"agent_id":"assistant"}'
$event = Invoke-RestMethod "$api/events" -Method Post -Headers $headers -ContentType application/json -Body '{"content":"Reply with QA-715"}'
$delivery = Invoke-RestMethod "$api/events/$($event.id)/deliveries" -Method Post -Headers $headers -ContentType application/json -Body (@{target=@{session_id=$session.id}; action='start_run'} | ConvertTo-Json)
Invoke-RestMethod "$api/runs/$($delivery.run_id)" -Headers $headers
```

模型请求默认启用流式输出。取得 `run_id` 后即可订阅正文，首段到达时 Run 可以仍在执行。

```powershell
curl.exe -N -H "Authorization: Bearer $env:LOOM_TEST_TOKEN" "$api/runs/$($delivery.run_id)/stream"
```

客户端按 `model_call_id` 和 `attempt_id` 拼接 `text_delta.text`。同一模型调用出现新的 `attempt_started` 时替换旧尝试，收到 `attempt_discarded` 时清除该次草稿。断线后用 `Last-Event-ID` 请求头携带最后收到的 SSE ID 续读。收到 `run_end` 后可查询 Run 的最终结果。首段推理与首段正文的到达时间分别记在模型调用的 `timing.first_reasoning_us` 和 `timing.first_content_us`，与 `timing.request_started_us` 一样使用 UTC Unix 微秒。

Run 会从受理推进到完成或失败，重复查询同一 ID 可取得最终状态。`LOOM_MODEL_ROUTES` 是首次启动的种子路由，例如 `{"local":{"base_url":"http://127.0.0.1:9000","model":"test","images":true}}`；每条路由可用 `api_key_env` 指向该提供方的凭据环境变量。此后路由持久保存在部署状态中，管理员可通过 `GET/POST/PATCH/DELETE /api/model-routes` 和 WebUI 的「模型路由」页运行时调整，不需要重启。每次变更与递增的版本号在同一事务提交；共享同一 HOME 的 `api` 与 `worker` 进程在解析路由或读取模型目录前核对共享状态里的版本号，落后时重新加载路由并刷新目录，因此保存后新建的 Run、结构化解释和回复建议都使用新路由。接口与页面只回显凭据引用和是否已保存直连凭据。直连凭据用 32 字节 base64 编码的 `LOOM_MODEL_SECRET_KEY` 加密后落盘，密文绑定路由 ID；每个服务进程只在发起请求时解出原始值，因此共享同一 HOME 的进程都要配置该主密钥。未配置该主密钥时，保存直连凭据会明确失败，环境变量引用路由不受影响。多个模型可用 `LOOM_DEFAULT_MODEL` 选定启动默认项，该默认路由不可移除。设置 `--home` 或 `LOOM_HOME` 选择持久目录，`--role api`、`--role worker` 可在同一主机、同一 HOME 中分别启动入口与执行进程。默认 `all` 同时启动二者。

网关使用模型别名且要求工具轮次回传推理时，在对应的路由中设置 `"replay_reasoning":true`。`GET /api/models` 返回实际启用值。DeepSeek 原名路由默认启用。仅在提供工具的请求发出前补齐缺失的 `reasoning_content`，保留提供方已有值，不改写历史。

收到 `attempt_finished` 时，按 `model_call_id` 查询即可读到已提交的 `finish_reason`。提供方把 DSML 工具标记写入正文时，该次输出作废，原响应及诊断保存到 ModelCall 的 `protocol_errors`，流式响应按合并后的消息保存。系统在重试预算内重试一次，仍然异常就以明确错误结束。只有结构化的 `tool_calls` 能触发执行。

## 到点回到同一个 Session

给 Agent 显式绑定内置工具 `set_wakeup`，她就能自己安排一次复查。到期可能发起额外模型调用，标准模板和 `loom.daily` 均不自动开启。One Server 也能用同一账号写入和查询。以下示例沿用上文的 `$api`、`$headers` 和 Session。

```powershell
$path = "$api/sessions/$($session.id)/wakeups"
$body = @{ key = 'build'; at = [DateTimeOffset]::UtcNow.AddMinutes(10).ToString('o'); reason = 'Check build results' }
$receipt = Invoke-RestMethod -Method Post -Uri $path -Headers $headers -ContentType application/json -Body ($body | ConvertTo-Json)
Invoke-RestMethod -Uri "${path}?key=build" -Headers $headers
```

记录由执行端持久计时，重启后补投过期提醒。用回执的 `revision` 改期或撤销。到期可查 `event_id`、`delivery_id` 和 `run_id`，再按 Run 核对实际结果。[操作与重试约定](docs/spec/reference/contracts.md#wakeups) · [本地离线恢复验收](tests/acceptance_wakeup.py)

### 接入外部宿主与持续收件

使用 `LOOM_HOST_TOOLS_JSON` 登记由外部宿主实现的工具。每项指定 owner、目标地址、保存凭证的环境变量名和工具签名，随后在具体 Agent 的 `tools` 中逐项绑定。RA 会验证 Run 身份并附上稳定的 ToolCall 标识。工具较多时可用 `deferred` 和 `toolset` 让模型通过 `search_tools` 按需加载签名。配置样例、失败重放规则和接口见[宿主工具](docs/spec/reference/contracts.md#host-tools)。

需要在多个 Run 间继续同一件事时，可将 Session 绑定到 [Matter](docs/spec/reference/contracts.md#matter)。工作期间收到的补充先排队，空闲时再合批启动后继 Run。需要 Agent 主动办事时可单独授予 `start_matter`、`forward_to_matter`、`inbox_status`、`pull_messages`。

本地运行 `cargo build --locked` 后执行 `python -B tests/acceptance_host_tools.py -v` 和 `python -B tests/acceptance_matter.py -v`。两套用例均启动临时 RA 和回环地址上的测试模型。

## 从 system prompt 追溯模型请求

Agent 创建或基础 `system_prompt` 的生效文本变化时，Loom 写入一条 `agent.system_prompt_updated` Event，`content` 保存完整指令。API 修改、Agent 自修改和 HOME 应用走同一套规则。将 A 改为 B 再改回 A，会得到三条按生效顺序排列的 Event。

Run 在受理事务中把同一 Agent 当前的基础事件固定为 `Run.system_prompt_event_id`。后续工具回执、Goal 续跑和 worker 重启都使用这个版本。该 Run 的 ModelCall 用 `base_system_prompt_event_id` 记录基础绑定，用 `system_prompt_event_id` 指向当轮完整指令。插件段落或 Goal 等运行时指令使完整文本发生变化时，Loom 写入当前 Run 的 `run.system_prompt_updated`。连续使用同一文本的调用复用同一事件。显式配置为空且没有附加指令时，事件正文为空，发给模型的消息列表省略 system 角色。

| 想查什么 | GET 路径 |
| --- | --- |
| 某个 Agent 的基础指令历史 | `/api/events?type=agent.system_prompt_updated&source=loom&agent_id={agent_id}` |
| 某版基础指令影响的 Run | `/api/runs?system_prompt_event_id={event_id}` |
| 某轮的完整系统指令 | 从 `/api/model-calls/{call_id}` 取 `system_prompt_event_id`，再读 `/api/events/{event_id}` 的 `content` |
| 同一 Run 使用某条完整指令的所有调用 | `/api/runs/{run_id}/model-calls?system_prompt_event_id={event_id}` |

升级已有 HOME 时，Loom 按 Agent 当时生效的修订创建基线。升级前已受理的 Run 继续按原快照工作，已有 ModelCall 可从其 `messages` 回看原文。

## 通知投递与恢复

通过 `delivery_contract` 发送的最终答复在首次投递前固定内容、目标和 Reply ID。`GET /api/replies/{id}` 可查尝试次数 `attempt` 和重试时的 `next_attempt_at`（Unix 秒）。HTTP 目标须列在 `LOOM_NOTIFICATION_TARGETS` 中。暂时无法确认时，`idempotent` 接收方按原键重试，`query_by_key` 接收方先查原键，仅在返回 404 时重发。其他接收方不会自动重发。

也可把答复交给 Session 已选的 OI Service。以下示例中的工具 ID 取自实际目录，发送和查收必须属于同一 Service。创建 Run 时校验选择，投递前重新核对授权和绑定。管理、工作区和需审批的操作不能用作回信目标。

```json
{
  "delivery_contract": {
    "target": {"tool_id": "office.mail.send", "query_tool_id": "office.mail.lookup"},
    "capability": "query_by_key"
  }
}
```

发送 Action 声明并接收 `delivery_id` 和 `content`，以 Reply ID 作为固定投递键，接收方应在持久落账后返回 `{"confirmed":true}`。使用 `idempotent` 时只传 `tool_id`，重复发送由接收方按 `delivery_id` 去重。使用 `query_by_key` 时，重试前调用 `query_tool_id`，只传 `delivery_id`。查到已确认即完成，仅明确返回 `{"found":false}` 才再次发送。

使用 Core 传输时，本地等待超时后，原命令可能还在执行。RA 会先查原命令的持久回执。收到迟到的成功确认就结束投递，原命令尚无终态时不会另发一条发送命令。确认状态不明时保留原投递键，便于管理员核对。

各执行副本用 `LOOM_NOTIFICATION_RETRY_SECONDS` 配置每次重试前的最短等待秒数，默认 `[1,5,30]`，最多 32 项，每项 1 到 86400 秒，`[]` 关闭自动重试。数据库保存到期时间，重启后继续计时。耗尽后仍未确认的 Reply 进入 `unknown`。同一所有者的管理员可对上述两种可恢复的接收方调用 `POST /api/replies/{id}/retry`（空请求体，可带 `Idempotency-Key`）。此操作只重新排队原答复，复用原投递键并累计次数。已停止或已完成的 Run 不再投递。

## 工具回执和推荐权限

单个 HTTP JSON 请求体上限为 12 MiB。文本工具结果和序列化后的 JSON 对象、数组默认超过 8 KiB 就转存为所属 Session 的 [Note](docs/spec/reference/home.md#persistence)，可用 `LOOM_NOTE_THRESHOLD` 调整。混合媒体保留原图片与分块顺序。旧历史里的大回执在推理和压缩前生成可复用的 Note 引用和短预览，历史原文保持不变。模型调用 `read_note` 默认取前 100 行、最多 8 KiB，可用 `next_cursor` 续页。已知关键词时用 `grep` 在正文里定位，每页默认 10 处命中。显式请求全文（`full: true`）或精确行区间受 `LOOM_NOTE_READ_BUDGET` 限制，默认 64 KiB。[Note 工具契约](docs/spec/reference/contracts.md#notes)

下述 CI 接口用于旧任务回执。原生 OI 调用只接受来自原对端的 Core 回执。

CI 通过 `POST /api/tool-calls/{id}/results` 提交回执，使用来源凭据并携带 `Idempotency-Key`。同一租户有多个 CI 来源时，在 `LOOM_AUTH_JSON` 的来源身份上设置 `source: true` 和 `source_id`，并在对应的 MCP 连接或导入的工具上设置相同的 `receipt_source`。宿主在派发时固定该绑定，其他来源即使知道调用 ID 和作业号也无法完成等待。无来源名称的凭据适用于采用租户级回执权限的旧连接。

输入框推荐可用 `PATCH /api/settings/composer-suggestions` 配置采样。以身份的 `owner` 和 `subject` 为索引，后者默认取 `owner`。例如下列设置允许审查员取用私有材料，每分钟最多采样三次，独立的请求超时为两秒。

```json
{"principals":{"team":{"reviewer":{"enabled":true,"read_private":true,"max_samples_per_minute":3,"timeout_ms":2000}}}}
```

## 验证

准备 Python 3.11+ 和 Node.js 20+。以下命令构建默认版本并运行本地测试。若使用自定义 Cargo target 目录，以 `LOOM_TEST_BIN` 指向编译得到的可执行文件。运行跨仓库、历史夹具及真实设备验收时按[联验手册](docs/acceptance/core-oi.md)选择对应的二进制文件和存储。

```powershell
cargo build --locked
cargo test --locked
python tests/acceptance_bus.py -v
```

单独验证事件分发可运行 `python tests/acceptance_bus.py -v`，使用本机模型夹具。要覆盖 Redis 专项故障，启动专用的 Redis 6.2+，将 `LOOM_TEST_REDIS_URL` 设为其连接地址，再运行同一脚本和 `cargo test --locked -- --include-ignored`。未配置测试 Redis 时，验收报告将 Redis 专项标为跳过。

`DEEPSEEK_API_KEY` 由测试终端的环境提供。测试产物包括每个断言组的结论、可执行文件摘要和脱敏的 HTTP 取证记录。输入框客户端例子在 [examples/composer.mjs](examples/composer.mjs)，上层只在用户点击发送后走正常投递。详细结果见[第一期验收记录](docs/acceptance/results-v1.md)。

当前发布按 [Core、OI、RA 联验手册](docs/acceptance/core-oi.md)验证原生配对、工具回执和多副本恢复，已采集的证据见[联验记录](docs/acceptance/core-oi-results.md)。

### 历史夹具和专项回归

仅历史 MCP 和本地执行器测试使用 `legacy-fixtures` 调试构建，部署使用默认特性。旧工作区脚本使用独立 HOME、本机模型夹具、真实 OIS、OIC 和四个已构建的 App。Windows 上从可截图的用户会话运行。将下列环境变量指向对应二进制、App 清单和本地 Playwright 安装目录。测试会在临时目录管理 Service、读取 Skill、截图并验证图片已经送达模型，最后撤下 Service。带 `--browser` 时还会用 Chromium 在页面绑定工具和核对 ToolCall。

```powershell
python tests/oi_workspace_e2e.py --ois $env:OIS_BIN --oic $env:OIC_BIN --management $env:OI_MANAGEMENT_MANIFEST --skills $env:OI_SKILLS_MANIFEST --capture $env:OI_COMPUTER_USE_MANIFEST --filesystem $env:OI_FILESYSTEM_MANIFEST --browser
```

浏览器测试读取 `LOOM_PLAYWRIGHT_MODULE`、`LOOM_BROWSER_EXECUTABLE`。服务测试可用 `LOOM_TEST_BIN` 指定可执行文件。可另加 `--live-text` 并设置 `DEEPSEEK_API_KEY`，让 DeepSeek 在单独会话里查找并读取合成 Skill。截图和视觉请求在本机模型夹具内验证。单独运行 `python tests/workbench_e2e.py` 可验收工作台管理、聊天修改自身、审批与 Note，以及窄屏交互。[跨仓验收脚本](tests/oi_workspace_e2e.py) · [工作台浏览器用例](tests/workbench_browser.cjs)

工作区管理联验使用 Loom OI 的 `scripts/build-workspace.py` 为当前系统构建的目录。编译 RA 后运行 `python tests/oi_workspace_manager_e2e.py --bundle <构建目录> --browser`。测试在临时目录启动真实 OIS、OIC 和三个官方 App，用本地模型夹具验证同机多项目、会话多选、工具去重和重启恢复。去掉 `--browser` 可只运行接口联验。
