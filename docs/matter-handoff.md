# Matter 交接与提醒

在同一 owner、同一 Agent 下调用 `POST /api/agents/{agent}/matters/{matter}/handoff`。传入正整数 `expected_revision`，可用 `expected_session_id` 锁定当前负责方。省略 `session_id` 会创建新会话。任一方还有未终结的 Run 时先收尾，核对过修订再试。重试同一请求不会再次切换。

可选 `opening` 包含 `source_session_id`、`event_id`、`instruction`。宿主核实当前来源会话属于该 Agent 且确实已接收这条输入。新会话只记录内部交接说明、原引用和目的事项修订。说明不给外部同意、地址或权限。投到已有事项的 `inbox` 也可带 `expected_revision` 和 `expected_session_id`。同一转交重投不能借机更改说明。

交接事务保留原有模型选择和已接收记录。未读 Inbox 迁往新目标。未触发的提醒保留原 ID、键和到期时间，更新会话并增加一版。旧版提醒扫描不能覆盖新去处。沿 `matter_handoffs` 查原会话及接手位置。既有历史仍可按原权限查询。已交接会话不能再接收新输入、启动 Run、设置提醒或重新绑定。本表从升级后成功的交接开始记录，不从旧对话推断缺失的历史。

在隔离环境运行 `cargo test --locked --bin loom-harness store::matter`。交接测试包括假来源、处理中断、同次重投、未读转移、旧位置失效和单次提醒投递。
