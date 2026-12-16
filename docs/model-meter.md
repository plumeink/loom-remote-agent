# 模型请求计量回调

部署方可用 `LOOM_MODEL_METER_URL` 和独立的 `LOOM_MODEL_METER_TOKEN` 配置 HTTPS 或回环 HTTP 计量服务。生产环境需在所有副本配置同一服务。两项都没配置时，不调用计量服务。单独缺少一项时不发起模型请求。凭据至少 32 字符。不得将计量服务作为模型工具注册。

RA 在每次请求前后以 Bearer 认证提交 JSON。例子中的 `number` 从 0 开始，协议重试有自己的序号。普通调用的 `kind` 为 `model`，压缩为 `compaction`，建议采样为 `suggestion`。建议采样只有会话、所有者和样本号，没有委派信息。回调不会传递提示词、工具参数、供应商口令或回答。

```json
{"attempt":{"owner":"one","run":"r","agent":"a","session":"s","matter":"m","call":"c","number":0,"kind":"model","model":"model-a"},"state":"open","usage":null}
```

仅 HTTP 204 表示新尝试获准。其他响应、失联或未能确认的首次开账都阻止发送。结束时使用完全相同的 `attempt`，把 `state` 改为 `settled`、`released` 或 `unknown`，`usage` 只含已报告的 `prompt_tokens`、`completion_tokens`、`total_tokens`，无数字则为空对象。计量服务应对重复结算去重。RA 只重试一次结算，不因丢失准入或结算回执重发推理。进程突然中断可能留下在途记录。需按原调用回执查证后补记终态。

[One 的请求计量实现](../../loom-one/docs/quotas.md)按所有者、调用号和序号去重。它以 HTTP 409 拒绝重复开账或互相矛盾的结算，以 HTTP 429 拒绝余额不足的尝试。
