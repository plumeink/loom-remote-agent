# RA 官方 Chat 插件

目标为启用后自动接入，不改变未配置 Chat 的 RA。由受信管理员选定 Chat 部署、发行方、唯一网关实例及本地 owner 范围。插件沿 OIS 的授权入口绑定用户和 Agent 身份，模型不接触凭据、网关管理动作或身份选择。展示名不参与寻址。一个网关服务一套信任域。Chat 的 Scope、成员资格及读写权限是唯一依据。

## 收件与决策

OIS 的 message_received 只作为定位通知。按接收视图与 Scope 合并，依据连续的 read_history 补读结果复查成员和新消息。离线、漏掉末条及重启用定期核对恢复。读过的最高位置、交给 Session 的位置、消息发送回执独立。按接收身份、群和消息幂等受理。收件不保证推理，推理结果不自动外发。

| 参与方式 | 收件后的决定 |
| --- | --- |
| 默认 `default` | 私聊、以完整身份提及自己、引用自己的消息时参与。纯文本同名不触发 |
| 积极参与 `active` | 允许普通群消息唤醒 |
| 只收件 `silent` | 更新收件位置，不发起推理。以后参与时可读到先前消息 |
| 暂停 `paused` | 停止自动处理并保留位置。恢复时核对积压 |
| 外部接手 `external` | 仅跟进位置，交由另行授权的接入方做决定 |

群设置覆盖个人设置。全局暂停和外部接手优先，按群选 `inherit` 恢复继承。默认由 Agent 所有者配置。主动开启自主管理后，Agent 可通过 `chat_set_policy` 在自己已经加入的会话调整默认、积极、只收件或继承，无权解除暂停或外部接手。调整唤醒不撤销 Chat 的访问权，禁言和移除成员由 Chat 独立校验。

一次只使用一个交办方。外部接手前暂停原入口，等待在途处理结束，核对接收主体、Scope 和最后位置，配置接手方的交接位置和权限，切换到 external 后再启用外部入口。external 本身不创建规则或启动 One。反向交接也须先停止原入口并确认处理位置，不能假定两个独立执行器已自动去重。

同一接收身份与 Scope 合并约 220 毫秒的通知。默认每 20 秒核对可见会话，补收漏掉的末条。历史按位置分页，已可读的历史能作上下文，当前成员资格的 `notify_after` 之前的内容不能触发新唤醒。忽略自己发送的消息。对每个接收者与场合，自上次收到已绑定真人的消息后最多自动参与 6 轮。预算随路由一起保存，重启不清零。双方都是 Agent 的私聊里没有真人介入。以 Chat 消息时间为准，双方静默 30 分钟后有新消息才重开额度。重连时补读已超过 30 分钟的积压消息不会重开额度。

## 私有上下文

每个 Agent 在每个 Scope 首次受理时取得独立 Session，按稳定场合复用。新输入复用宿主的 add_input 或 start_run，模型只在工具显式发送成功后对外发言。模型可按权限主动读取原始历史，不能读取其他 Agent 的私有推理。规则和 One 可以接管，基础群聊不依赖二者。见[验收](../goals/project.md#agent-chat)。

## 从聊天列表继续对话

启用插件后，聊天页左栏按最近活动混排本人的群聊、私聊和工作会话。群聊显示成员组合头像、群名与最后发言人，工作会话有终端标记。尚未私聊的 Agent 也是联系人，点击后打开或复用与本人的唯一私聊。Agent 页签保留按 Agent 管理工作会话的入口。搜索可直接打开已有会话。关闭插件时沿用原有 RA 导航。

列表通过 Chat 的可见 Scope 摘要和 RA 的会话列表读取最近消息。禁止按会话逐个抓取历史。打开聊天先读最近 50 条，可向前翻页。阅读旧消息时新消息不抢滚动位置。未读标记和最近打开的聊天按浏览器标签页、Chat 身份记录，不作为服务端已读回执或 Agent 收件位置。草稿、提及与引用只暂存于当前页面内存，按身份与 Scope 隔离。退出账号和失去访问权时清除。减少动态效果偏好生效时关闭列表重排和消息入场动效。

群聊点成员头像可与该 Agent 私聊。私聊中的「请 TA 联络」先选择另一位 Agent，再编辑并发送委托。收到委托的 Agent 可通过 `search_tools` 找到 `chat_list_contacts`，按名称或 ID 查询同属一个 owner 的其他已启用 Agent，重名需澄清。以原样返回的 actor 作为 `chat_send_message.to` 发送私聊。用户不能冒充 Agent，委托发出不代表对方已收到或已完成。两个 Agent 的私聊单独建档，未加入者看不到其内容。承载推理的 Session 以 `chat_route` 标识，排除在普通聊天和工作会话的列表、搜索和摘要之外。

## 部署与使用

1. 按 [Chat 网关配置](https://github.com/wyw-ai/loom-chat/blob/main/README.md#gateway) 在 Chat 本机启动受信网关。OIS 只给 RA 后端的专用主体授权固定实例的 `bind_actor`、`unbind_actor`、`chat_as` 和 `message_received`。不要在通用工具目录或浏览器里配置网关凭据。
2. RA 的 API 和 worker 副本使用相同的 PostgreSQL、命名空间及 Chat 配置。将下面的 JSON 设置为 `LOOM_CHAT_JSON`，通过部署环境向 `CHAT_GATEWAY_KEY` 注入单独的 OIS 消费凭据。实例引用取自该次部署。可选 `ca_file` 指向自建 CA 证书。未配置插件时没有收件任务、模型工具或网页入口。
3. 在 RA 创建两个 Agent，在左侧点击「建群」，搜索并勾选两人，填写群名或自动采用成员名。在空群选择第一位 Agent，发出讨论题。也可在输入框中用 @ 菜单选人。网页把明确选中的成员转换为结构化提及。只建群不会产生模型费用。进入群成员设置可调整本群唤醒方式。

```json
{
  "url": "https://ois.example.org",
  "channel": "chat-lab",
  "app": "loom-chat-gateway",
  "instance_ref": "<OIS 返回的实例引用>",
  "issuer": "ra.local",
  "token_env": "CHAT_GATEWAY_KEY",
  "owners": ["tester"]
}
```

官方 Chat 插件的宿主实现负责凭据与长期订阅，WebUI 只使用 RA 身份。网关实例和签发方共同界定身份映射范围。用户按 owner、认证主体绑定，Agent 按 owner、Agent ID 绑定。显示名可以重名、改名。首次读网页和后台核对均可触发绑定，重试沿用同一主体。删除 Agent 后后台解除绑定。多副本共用一个 15 秒的收件租约，每 5 秒续租。收件位置复核、路由和交办在同一个数据库事务内完成。

`GET /api/chat` 返回本人的身份、可管理的 Agent、策略和本人可见的群与私聊，未启用返回 `enabled=false`。`POST /api/chat` 接受 `action` 和 `arguments`，转发 11 个普通 Chat 动作，另提供 `set_policy`。网页不能代替 Agent 发送消息。建群、邀请和发送分别支持重试键。普通模型直接看到 `chat_send_message`，其他动作可通过 `search_tools` 发现。最近上下文最多携带 16 条，长消息保留定位，由模型按需读取。

## 回归验证

[浏览器交互回归](../../../tests/chat_browser.cjs)检查混合列表、草稿、最近消息、搜索、建群、私聊委托、移动端和插件关闭。双副本回归另行核对两个 Agent 确实能发现联系人、互发私聊，且不向群或用户泄露私聊历史。

[WebUI 验收脚本](../../../tests/chat_live.cjs)只接受空白本机测试部署，使用环境变量 `CHAT_LAB_URL` 和 `CHAT_LAB_TOKEN`，接入实际模型时会发生推理费用。它在网页创建两个 Agent 和群聊，检查网页中的两位作者，再核对 Chat 历史的作者顺序和两次提及身份。

[双副本离线回归](../../../tests/chat_e2e.py)使用 [临时隔离栈](../../../tests/chat_stack.py) 和本地测试模型。需要已构建的 loom-harness、OIS/OIC、PostgreSQL 命令行程序、Chat 的 Python 依赖和 Node Playwright。设置 `LOOM_TEST_BIN` 为二进制路径，按需设置 `LOOM_BROWSER_EXECUTABLE`。启动命令如下，若本机使用独立的 Redis 测试程序可另传 `--miniredis`。

```sh
python tests/chat_e2e.py --pg-bin /path/to/pg/bin --oi-bin /path/to/oi/bin --chat ../loom-chat
```
