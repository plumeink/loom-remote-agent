# Matter 接待、交流延续与路由函数

普通工作 Session 由调用方选定，可以在没有 Matter 的情况下工作。使用 [Chat 插件](chat.md) 的同一个 Agent 可以同时拥有群聊、私聊、长期事项和直接创建的工作 Session。聊天列表按 Scope 展示。收件由各个 Agent 独立安排，不要求用户选择内部 Session，也不要求部署 One。

## 谁来接话

| 决定 | 归属与边界 |
| --- | --- |
| 能否读、谁发给谁、回到哪里 | Chat 记录 Scope、身份、成员、原消息和发送回执。收到一条消息不能由此增加工具权限。 |
| 是否唤醒 | 接入插件执行参与设置、防自回和自动轮数限制。外部接手时只有外部执行器负责唤醒。 |
| 已知的回应交给谁 | RA 查询收件方自己在这次交流里建立的关联，精确命中后找到 Matter 当前 Session。 |
| 无确定关联但存在可验证的线索 | RA 用该 Agent 的本地 Lua 函数从本次允许的候选中选一个，或交给接待。 |
| 需要读懂语义或澄清 | 由接待的 Agent 在实际处理来信的那一轮决定。可以直接聊天、查资料、使用已授权工具、转交、认领或另开事项。 |
| 重复误投是否值得修改程序 | 所有者或获明确授权的主 Matter 可以维护策略。普通接待和办事不等待主 Matter 批准。 |

空闲指还保留接待资格，允许已有历史和正在运行的 Run。对同一个收件 Agent，在同一站点和同一可信交流场合、当前受众范围内至多有一个有效空闲接待位置。按需创建。三个 Agent 都在两个群里，彼此有三段私聊时，共有六个群接待位置和六个私聊接待位置，无需预先启动十二个模型。进入具体 Matter 后，消息仍以原场合和原受众为准。交接更换 Session 时沿用稳定的 Matter。其他场合涉及同一件事也不能把未授权的原文或回复地址直接复制过去。

### 一个交错的过程

1. A 在产品群问 B 发布进展。B 在技术群同时跟 C 核对迁移风险。两个群身份分别校验，B 可以同时在办多件事，C 也可以有自己的不同划分。
2. B 私聊 C 先交办登录、再交办支付复测。发送工具记录各自发件依据。C 可以在自己的一个回归事项内处理，且保留两个独立的回复来源。C 第一次收到请求时，由自己的接待决定归属。B 的 Matter ID 没有跨 Agent 选中 C 的上下文的权力。
3. C 先汇报支付，再汇报登录。若属于当前唯一的回复来源，发送工具可以自动延续原交流。处理多个输入时要明确所答的那条。两个“已通过”在 B 侧分别沿本方记录查回具体事项。用于接续的 `continuation_of` 和用户界面可见的引用回复相互独立。文本里伪造编号不起作用。
4. 一条完全无引用、无隐藏接续的自然来信也可以继续。若 B 刚才私聊 C，分别让他从“今晚 / 明早”和“今晚 / 周五”选复测时间，在真实发送时附 `expected_answers`，收到“明早”有唯一匹配，收到“今晚”需核实。对方突然说“晚上一块儿玩吗”就由接待正常交流。只有一个活跃事项不足以证明下一句话属于它。
5. 归属不清时接待可以询问对方。确认一段交流的目标后再移交，单次转交默认只对本次生效。多件事在一条消息中出现时分开办理，保留一名回复方。需要自己汇总时在转交或另开事项时指定 `retain_reply=true`，否则首次转交默认同时移交本次对外答复责任。见[发件约束与验收](chat.md#发送与接续)。消息归属只决定去哪里处理，发布、付款或其他操作仍须独立审批与授权。

## 函数契约

函数属于 RA 本地的收件路径。宿主在执行前按身份、Scope、对方和受众核验交办、回复与接续，直接处理可信的唯一关联。多个已确认的关联相互矛盾时交给接待。无需单独的 Dispatcher 服务、远程 Code Mode 调用或分类模型。Code Mode 可以帮助编写程序和准备样例，实际收件直接在宿主的 Lua VM 中执行。

典型输入如下。程序看不到可任意寻址的 Matter 或 Session 表。`slot` 只在本轮候选快照中有效，下一条输入会重新分配。

```json
{
  "message": {"source":"chat", "scope":"s1", "author":{"issuer":"site","subject":"c"}, "text":"明早"},
  "candidates": [
    {"slot":1, "title":"登录回归", "expected_form":true},
    {"slot":2, "title":"支付回归", "expected_form":false}
  ],
  "incomplete":false,
  "conflict":false
}
```

- `expected_form` 由宿主按仍然有效的等待与明确选项匹配。`exact_ref` 是可选的已核验对象引用标记，只有来源确实提供可靠依据时才使用，不能从聊天正文推断。标题、近期活动和相似用词只能提示候选。
- [官方 Lua 函数](../../../src/catalog/matter_route.lua) 只接续唯一匹配的候选。来源可增加已授权的结构化信息。脚本可解析稳定格式，仍受宿主的候选范围和冲突检查约束。一次只能返回 `{kind="continue",slot=1}` 或 `{kind="receive"}`。`slot` 必须是当前连续编号中的整数。接待结果不能附带目标。可选 `reason` 限 32 字节小写英文字母与下划线。自定义结果统一由宿主记为 `custom` 或 `custom_receive`，不把脚本提供的内容当作系统依据。
- 每次使用独立 VM。可用 `assert`、`error`、`ipairs`、`select`、`tonumber`、`type`、`string`、`table`、`utf8` 和去掉随机数的 `math`。没有文件、网络、数据库、模型、工具、时钟或跨输入持久状态。代码以文本提交，最大 16 KiB。沿用 Core 的 16 MiB 内存和指令预算。候选最多 8 个，输入上限 64 KiB。候选被截断、证据冲突或有多个命中时返回接待。
- 脚本失败、越界、尝试指定任意目标或覆盖已核验的匹配时，当前输入交给接待。Chat 对当前绑定和 Agent 修订记录连续异常，达到三次后改用官方函数。真实投递还要复核快照，按原消息身份去重并入队。已经登记的消息不会因后来改规则而重新投递。

## 主 Matter 如何维护规则

所有者可以在创建或更新 Agent 时指定自己的主 Matter。以下是允许修改路由的最小配置。可以先声明 `main_id`，但它在宿主中完成绑定前没有写权限。仅启用常规自我管理不会授予此权限。网页「自我管理 → 额外开放 → 事项路由」提供该授权的单独开关。

```json
{
  "matter":{"main_id":"life","routing":null},
  "self_management":{"enabled":true,"fields":["matter.routing"]}
}
```

1. 由主 Matter 的当前 Session 在真实 Matter Run 中调用 `self_get({"fields":["matter.routing"]})`。宿主查验当前 Agent 的授权、Run 的 Matter 和持久的 Session 绑定。其他事项、直接工作会话、过期 Session 和临时分支没有此写权限。返回的 `matter.default_code` 可作起点，`matter.routing` 缺省或为 `null` 时继承官方实现。启用 Chat 且已绑定时，`matter.chat_metrics` 只汇总本站、该 Agent 当前修订的 `decisions`、`consecutive_errors` 和 `fallback_active`，不返回私聊原文、群名或联系人。
2. 少量纠错直接移交即可。只有在多次碰到可核实的相同格式时才需要改程序。调用 `context_preview` 回放 1 至 16 个有权使用的快照。`patch` 可省略，提供时仅允许修改 `matter.routing`。每项比较已配置的 `current` 与拟发布的 `draft`。预览不触发投递、模型调用、修改计数或发布。线上是否已回退看 `chat_metrics.fallback_active`。
3. 验证换序、同名、冲突、无候选、权限变化和报错情况。确认后调用 `self_update`，提交相同的 `patch`、刚才读取的 `expected_revision` 与变更原因。保存前先在空候选、一个候选和带匹配的两个候选上试运行。无效函数拒绝保存。写入受 Agent 修订和主 Matter 当前绑定约束，不能修改 `main_id` 或自授权限。修改从下一次收件判断生效。
4. 用 `self_history` 查回变更来源、原修订和原因。需要撤销时，可仅把 `matter.routing` 更新为 `null`，或以 `self_restore` 恢复旧修订中当前仍有权修改的字段。后者也会恢复本 Agent 同时授权的其他可写字段。历史恢复依照当前权限校验。所有者变更主 Matter、撤销授权后，原 Session 不能再修改程序。

下面的回放只演示如何在用户采用固定格式 `[标题]` 时延续一段交流。候选同名或没有显式格式就接待。实际维护应保留需要的默认分支，并另外测试普通消息。

```json
{
  "patch":{"matter":{"routing":{"code":"return function(ctx) local tag=ctx.message.text:match('^%[([^%]]+)%]') local hit for _,v in ipairs(ctx.candidates) do if v.expected_form or v.exact_ref or (tag and tag==v.title) then if hit then return {kind='receive'} end hit=v.slot end end if hit then return {kind='continue',slot=hit} end return {kind='receive'} end"}}},
  "routing_cases":[
    {"message":{"source":"chat","text":"[支付] 有进展吗"},"candidates":[{"slot":1,"title":"登录"},{"slot":2,"title":"支付"}]},
    {"message":{"source":"chat","text":"[支付] 有进展吗"},"candidates":[{"slot":1,"title":"支付"},{"slot":2,"title":"支付"}]},
    {"message":{"source":"chat","text":"周末有空吗"},"candidates":[{"slot":1,"title":"支付"}]}
  ]
}
```

若当前采用官方规则，三个样例当前均走接待。草稿仅在第一个样例选择位置 2。能找到唯一候选与能够批准实际操作是两个独立判断。
