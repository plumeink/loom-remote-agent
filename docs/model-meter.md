# 模型请求计量回调

### 无会话的结构化解读

拥有 Agent 的宿主可向 `POST /api/agents/{id}/interpret` 提交 `instruction` 和 `input` 对象。指令最多 8192 个 UTF-8 字节，输入压紧后最多 65536 字节。来源凭据不可用。只使用该 Agent 当前默认模型，调用方不能指定路由、工具、会话或历史。成功返回 `attempt`、`model`、`usage` 和 JSON 对象 `output`。未正常结束、夹带工具调用、截断或解码失败时拒绝结果。

该调用占用后台并发名额，采用现有 `kind=model` 计量。计量中的 `session` 和 `call` 均为本次 `interpret-` 开头的尝试号，不创建 Session 或 Run。每次重试都会形成新尝试。宿主负责材料授权、提交前复核和结果去重。模型响应本身不能授权后续操作。

### 计量服务

部署方可用 `LOOM_MODEL_METER_URL` 和独立的 `LOOM_MODEL_METER_TOKEN` 配置 HTTPS 或回环 HTTP 计量服务。生产环境需在所有副本配置同一服务。两项都没配置时，不调用计量服务。单独缺少一项时不发起模型请求。凭据至少 32 字符。不得将计量服务作为模型工具注册。

RA 在每次请求前后以 Bearer 认证提交 JSON。例子中的 `number` 从 0 开始，协议重试有自己的序号。普通调用的 `kind` 为 `model`，压缩为 `compaction`，建议采样为 `suggestion`。建议采样只有会话、所有者和样本号，没有委派信息。回调不会传递提示词、工具参数、供应商口令或回答。

```json
{"attempt":{"owner":"one","run":"r","agent":"a","session":"s","matter":"m","call":"c","number":0,"kind":"model","model":"model-a"},"state":"open","usage":null}
```

仅 HTTP 204 表示新尝试获准。其他响应、失联或未能确认的首次开账都阻止发送。结束时使用完全相同的 `attempt`，把 `state` 改为 `settled`、`released` 或 `unknown`，`usage` 只含已报告的 `prompt_tokens`、`completion_tokens`、`total_tokens`，无数字则为空对象。计量服务应对重复结算去重。RA 只重试一次结算，不因丢失准入或结算回执重发推理。进程突然中断可能留下在途记录。需按原调用回执查证后补记终态。

[One 的请求计量实现](../../loom-one/docs/quotas.md)按所有者、调用号和序号去重。它以 HTTP 409 拒绝重复开账或互相矛盾的结算，以 HTTP 429 拒绝余额不足的尝试。

启用计量后 `attempt.route` 使用 SHA-256 的小写十六进制。输入是 UTF-8 编码、无空格 JSON 数组 `[实际 chat/completions URL, 凭据环境变量名或 null]`。计算过程不读取凭据值。部署方在 One 按相同的 `base_url`、`api_key_env` 和模型名绑定账户。普通会话、压缩和建议均由实际发送方填写该值，模型无权指定。更换账户时需更新凭据槽名与授权，防止继续沿用旧绑定。

结束回调在顶层携带 `receipt`。它是供应商 JSON 响应 `id` 的 UTF-8 SHA-256 小写十六进制，缺失时为 null。流式响应中的编号一致时，即使流中断，仍可用摘要对账。编号相互矛盾时保留未知，不能选取其中一笔。多账户策略要求成功结算时提供摘要，未能确认时保持占用。One 经只读账本核实费用后，RA 仍会如实报告原来的推理中断。费用核销不会触发重试或让缺失的回复重新出现。
