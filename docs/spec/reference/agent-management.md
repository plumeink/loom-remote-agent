# Agent 自我管理与 Remote Agent 管理契约

[目标与验收](../goals/agent-management.md) · [调用链](../architecture/oi-integration.md#ra-management) · [HOME 文件视图](home.md#ra-home)

> 本页的外部能力装配与管理 Action 按[实例选择目标](oi-http-workspaces.md#app-selection)描述，待实现。切换时 `list_capabilities` 替代 `list_services`，创建和修改会话使用 `selection`，不再接受 `services`、`workspaces` 两组旧选择。不改变 Agent 自我管理和本地 Toolset 的职责。

## 模型怎样选择入口

| 谁想做什么 | 唯一常规入口 | 由谁确定目标 |
| --- | --- | --- |
| 查看或调整自己的定义、工具和默认选择 | RA 内置 `loom.self` | 宿主从当前 Run 取得 Agent，不接受目标 ID |
| 管理其他 Agent、指定 Session、Run、目录或实例 | 已授权的 `remote-agent` 实例操作 | 调用者指定获准目标，RA 沿实际归属核验 |
| 编写项目代码、脚本、文档 | Session 选中的项目 Workspace | OI 解析工作区实例与项目根 |

`ra-home` 是 RA 资源的文件视图。需要维护已有 YAML 或对接文件脚本时，维护者可单独使用它。常规 Agent 无需挂载它，也不把它列为项目候选或自我管理的备用路径。用户通过 WebUI 管理同一份资源。任何入口成功一次即完成变更，无需同步写另一份文件。

## HTTP 管理、授权与已有 Session

创建或修改 Agent 时，`context_plugin` 必须指向调用了 `loom.register_context` 的插件实例。只提供压缩提示的 `compaction` 包不能用作上下文选择器。保存时校验实际注册结果，调用时再次检查当前版本，缺少钩子时返回插件 ID 和 `loom.context`。

**目标选择。** 使用 `list_capabilities` 读取获准发现的实例、项目和操作。Agent 配置在当前授权内维护允许范围和默认值。Session 的 `selection` 包含具体对象引用与操作范围。已有会话读回选择及修订，按同一份选择切换应用和设备分组。提交时核对 `expected_revision`，遇到冲突先重读，不能用当前筛选页覆盖完整集合。`list_workspaces` 仍负责项目查询。刷新候选、刷新本轮工具与修改选择分别处理。

<a id="service-baseline"></a>

### 上线版已有会话（仅供核对）

以下是[现行 Service 版](oi-http-workspaces.md#service-baseline)的操作方法。对已发现的 OI Service，`tools` 中选择 `{"toolset":"office.browser"}` 还需要 `grants.toolsets` 授权，或有权使用其中的部分成员。没有任何成员授权时，创建或修改选择会返回 `invalid:` 并列出缺少授权的集合 ID。单项授权只展开对应成员。普通用户不能通过选择集合扩大权限。

**已有 Session 固定自己的 Service 选择。** 给 Agent 新增授权或刷新目录不会改变已选集合。需要让旧 Session 使用新 Service 时，按以下步骤操作。

1. 读取 `GET /api/sessions/{id}` 的 `revision`、`services` 和 `unselected_toolsets`。最后一项列出当前 Agent 已选择、有权使用，但该 Session 未选的普通 OI Toolset。空数组表示没有差异，`null` 表示当前无法核对目录。它不包含工作区和需显式开启的管理 Service。
2. 从差异中选出需要的集合，`PATCH /api/sessions/{id}` 提交完整选择和 `expected_revision`。例如 `{"services":["office.docs","office.browser"],"expected_revision":"s-…"}`。只传新增项会移除原选择，`[]` 会清空选择。遇到 409 时重新读取后合并。
3. 新 Run 按新选择生成目录。若 Code Mode 返回 `TOOL_NOT_IN_DIRECTORY`，先核对工具名及该 Session 的选择。只有实际权限拒绝才按 `FORBIDDEN` 排查。

### 删除未使用的 Agent

 所有者或管理员可调用 `DELETE /api/agents/{id}`，可在 JSON 请求体中传 `expected_revision`。过期修订或已有任何 Session、Run 引用都会返回 409。成功后删除目录项、配置版本与动态管理授权，保留审计事件和退役标记，该 ID 不可再用。单机 HOME 清理对应的 `agent.yaml`，如本地文件有未应用的修改则保留并返回 `declaration_retained: true`。

<a id="self"></a>

## 当前 Agent 的七项操作

`loom.self` 是内置 Toolset。下表列出模型调用名，`?` 表示可选。复用 `context_preview` 和统一的 `refresh_context`，同一工具只登记一次。宿主直接处理自身定义的查询和变更，未接入 OIS 或没有 Code Mode 执行器时也能使用。涉及远端的可用性按最近一次核验标明，无法确认授权的成员不可派发。

| 工具 | 参数 | 返回与行为 |
| --- | --- | --- |
| `self_get` | `fields?` | 自身 ID、简介、可见配置、当前修订、允许自改的字段。区分已保存定义与当前 Run 实际采用的修订。 |
| `self_capabilities` | `kind?, query?, cursor?` | 按工具、Toolset、模型、Workspace 或 App 实例查询。区分当前可用、已获准但未绑定或未选、来源不可用，说明下一步。 |
| `self_update` | `patch, expected_revision, reason?` | 只提交需要改变的字段。成功返回新修订、变更摘要及各项生效时机。 |
| `self_history` | `cursor?, limit?` | 按修订回看自己的变更、来源、原因和时间，按当前可见范围过滤。 |
| `self_restore` | `revision, expected_revision` | 从指定历史修订提取当前允许自改的字段，按现行权限验证，提交新修订。 |
| `context_preview` | `patch?, routing_cases?` | 只读试算指令与工具差异。获授权的主 Matter 可另用 `routing_cases` 对照现有与拟议的接待规则，无实际投递。详见[事项路由](matter-routing.md)。 |
| `refresh_context` | `scopes?` | [刷新当前 Run](#refresh-context) 的指令、已选 OI 工具或 Skill 索引。不写 Agent 配置。 |

默认提供自身只读信息。RA 将本 Run 获准的自身操作直接提供给模型，原生名称按当前工具目录映射，模型无需把逻辑 ID 转写成函数名。未开放自改时不展示写操作。工具描述不携带完整目录或历史。`self_get` 给出当前可改范围，`self_capabilities` 按需列举可选资源。相同 Tool ID 经多个 Toolset 引用仍只出现一次。Agent 无需学习 OIS 配对、HOME 路径或数据库结构。

在 WebUI 的 Agent 设置中打开「自我管理」并勾选字段。通过 API 配置时，同一策略写作 `{"self_management":{"enabled":true,"fields":["instructions.self"]}}`。`enabled` 默认为 `false`。开启后省略 `fields` 使用常规范围，显式传 `[]` 保持只读。`instructions.owner` 为 `null` 时继承宿主默认指令，空字符串表示明确留空。`system_prompt` 返回两段组合后的有效文本。

默认指令要求在现有信息足够时直接回答，缺少必要信息或需要执行操作时才调用工具。工具由模型按任务选择，宿主不按问候语、语言或首轮位置拦截。查询自身配置、查看权限和预览上下文只服务于相关任务。[默认指令](../../../src/store/prompt.rs)与[环境摘要](oi-http-workspaces.md#environment)合计最多 500 个 UTF-8 字节。自定义指令、Agent 自写指令、插件、目标约束和工具签名各自独立，宿主不按此限额裁剪它们。

启动时本地 HOME 按声明重新装配。共享目录在默认指令更新时为明确继承且有效文本已变化的 Agent 发布新修订和提示词事件。保留自写指令、显式留空和所有自定义内容。已接收的 Run 仍使用自己的快照。

`refresh_context` 由模型直接调用。其余操作也可在授权的 Code Mode 中按同一名称使用。内部逻辑 ID 供配置、授权和审计使用，例如 `self.get` 对应模型调用 `self_get`。外部实例操作按 `search_tools` 返回的名称和目标调用。

<a id="refresh-context"></a>

### 刷新当前 Run

Agent 先保存变更，想让当前任务用到它时再调一次 `refresh_context`。参数是 JSON 对象，省略 `scopes` 等价于同时刷新三项。指定时传非空数组，重复值、未知范围和额外字段均拒绝。

| 调用 | 当前 Run 从下次新组装的 ModelCall 起看到什么 |
| --- | --- |
| `refresh_context({"scopes":["instructions"]})` | 读取当前 Agent 最新生效的所有者指令和自写指令。返回 `instructions.changed` 和 `event_id`。宿主单独追加一条 `system` 补充指令，说明完整替换范围。重复刷新相同版本不追加副本。 |
| `refresh_context({"scopes":["tools"]})` | 复核[已选的 OI 工具](oi-http-workspaces.md#refresh-tools)，返回 `added`、`removed`、`blocked` 与 `revision`，按 `added_routes`、`removed_routes` 区分同名操作的不同目标。原生签名、搜索和 Code Mode 使用同一版目标与参数。 |
| `refresh_context({"scopes":["skills"]})` | 对已选且获准的项目调用 `list_skills`。`skills.index` 按项目给出 `target`、列举与读取入口以及 Skill 名称、简介和引用。`skills.status` 区分 `refreshed`、`partial`、`unavailable`、`no_workspace`。按需调用 `read_skill` 读取正文。 |

Skill 刷新保留原有审批和异步回执流程。预览最多覆盖前 8 个工作区，合计最多 24 条，名称和简介分别限 80、160 字符。通过 `issues`、`truncated` 和可用的 `next_cursor` 判断是否继续查询。增删改计数只比较可见索引，首次以空索引为准。只刷新 Skill 时不会顺带选入新工具，同时刷新时先按最新工具范围查目录。已经读过的正文按历史保留，正文更新后需要重新读取。

WebUI 修改任一段指令时默认勾选「同步到进行中的运行」。对应 `PATCH /api/agents/{id}` 在指令字段之外携带顶层 `"refresh_context":{"scopes":["instructions"]}`。宿主在保存修订的同一事务中，给该 Agent 尚未交付最终答复且仍可继续推理的各个 Run 绑定新指令事件。响应中的 `context_refresh.run_count` 表示新绑定的 Run 数量，不代表模型已执行。请求选项和回执均不保存为 Agent 配置。未勾选或 API 未带该选项时不主动同步。等待中的 Run 仍等原触发条件，已结束的 Run 不会重开。

刷新不会改写已登记的请求、增加模型调用、授予权限或更换模型。新 Run 仍直接装配最新定义，具体记录见[刷新与调用追溯](../architecture/runtime.md#run-tool-refresh)。

**模型只需知道的选择规则。** 对话中描述自身能力时使用短说明，按实际装配省略不可用的部分。例如同时有两种能力时可写成下面两句。

> 查看或调整自己的配置，使用自身工具。管理其他 Agent、会话或运行，先搜索获准的管理操作。

**避免重复入口。** 同一部署内，模型修改当前 Agent 的定义只用 `self_update` 或 `self_restore`。管理 App 对该调用者的定义修改范围排除自身，不能用 `update_agent`、`restore_agent` 或 `delete_agent` 绕过这个边界。其他部署中恰好同名的 Agent 按实际部署与资源身份判断。自己的其他 Session、Run 和共享插件仍是独立资源，沿用各自授权。没有权限时说明缺少的操作或字段，不建议换文件入口重试。

<a id="fields"></a>

### 字段与生效时机

所有者决定是否开启自我修改以及可改字段。开启后，默认范围取下表“常规”各项与实际授予范围的交集。可单独缩小到仅能维护 `instructions.self`。写入能力不附带授权能力。

| 作用域 | 字段与限制 | 生效时机 |
| --- | --- | --- |
| 常规 | 简介 | 重新读取资料时立即可见。已提交的模型输入保持原样。 |
| 常规 | `instructions.self`，只维护自己的工作方法 | 下次 Run 自动采用，或显式刷新当前 Run 的 `instructions`。 |
| 常规 | 已获准的 Tool / Toolset 绑定 | 下一 Run 常规装配，或主动刷新后从下一次 ModelCall 使用可刷新的成员。已登记的请求保留原签名。 |
| 常规 | 默认项目与实例选择，只能在已有允许范围内选择 | 下次按默认值创建 Session。已有会话的选择包括显式空集都保留。 |
| 常规 | `extensions.<instance-id>` 中允许 Agent 维护的配置 | 通过对应实例的 schema 校验后，下一 Run 采用新修订。 |
| 另行开放 | 名称、头像、已获准的模型及推理参数 | 资料更新立即可见，模型和推理参数从下一 Run 生效。 |
| 禁止自改 | ID、所有者、模板来源、`instructions.owner`、授权与可委托范围、自改策略、允许的项目、实例和操作范围、共享插件设置、系统配置及凭据 | 整次拒绝，嵌套替换、清空父字段、历史恢复和文件覆盖也受此限制。 |

Agent 基础指令依次装配 `instructions.owner` 和 `instructions.self`，分别保留来源。前者由所有者维护，后者用于记录工作方法。动态 section 按既有作用域装配。宿主在工具派发时独立核权。新指令不会重新解释当前 Run 的历史、替换在途请求或恢复被撤销的授权。

例如开发助手刚验证发布结果的查询方式，可以先用 `self_get` 取得修订并保留原有自写内容，再向 `self_update` 提交以下变更。需要在原 Run 使用新指令时再调用 `refresh_context({"scopes":["instructions"]})`，否则下次 Run 自动采用。

```json
{
  "expected_revision": "r17",
  "patch": {
    "instructions": {
      "self": "发布后保存 release_id，用它核对上线结果。operation_id 用于查看单次操作进度。"
    }
  },
  "reason": "记录已验证的发布检查步骤"
}
```

<a id="actions"></a>

## 通过 OI 管理 RA

RA 通过内嵌 OIC SDK 登记 `remote-agent`，由 OIS 核验来源并自动发布允许开放的成员。下表列出 **28 个可发布的 Action**。模型只通过 `search_tools` 发现本 Session 可调用的成员，按[实例调用规则](oi-http-workspaces.md#tool-exposure)经 Code Mode 调用。例如原名发布的 `get_agent` 对应模型名 `remote_agent_get_agent`。多个目标时按 `target` 区分。没有固定名称特权、整包授权或额外注册工具。跨仓契约见 `wyw-ai/loom-oi` 的 `docs/spec/reference/remote-agent.md`。

### Agent 与交办

| Action | 参数 | RA 的处理 |
| --- | --- | --- |
| `list_agents` | `query?, cursor?, limit?` | 列出可见 Agent。 |
| `get_agent` | `agent_id, fields?` | 返回可读字段和当前修订。 |
| `create_agent` | `name, spec` | 校验新定义和调用者可授出的范围，返回新 ID 与修订。 |
| `update_agent` | `agent_id, patch, expected_revision` | 按目标和字段核权，提交局部修改。 |
| `delete_agent` | `agent_id, expected_revision` | 要求独立删除权限并核对修订。和 HTTP 共用退役流程，有 Session 或 Run 引用时拒绝。 |
| `list_agent_revisions` | `agent_id, cursor?, limit?` | 列出可见变更历史。 |
| `restore_agent` | `agent_id, revision, expected_revision` | 按当前权限和可用资源恢复为新修订。 |
| `preview_agent` | `agent_id, patch?` | 只读预览有效配置与可用能力。 |
| `call_agent` | 固定入口 `content, occasion_key?`，受限动态入口 `agent_id, content, occasion_key?` | 只向 Agent 交办，返回可靠收件凭据，由目标选择 Session。 |

固定入口的契约不接受 `agent_id`。动态入口只接受发布范围与调用者权限共同允许的 Agent。两种入口都不接受 `session_id`。已知要延续哪一条会话时选择 `send_message`。收件成功后，需另有查询权限才能读取执行结果。

### Session 与 Run

| Action | 参数 | RA 的处理 |
| --- | --- | --- |
| `list_sessions` | `agent_id, cursor?, limit?` | 枚举目标下获准查看的会话。 |
| `get_session` | `session_id` | 读取会话及其修订。 |
| `create_session` | `agent_id, title?, selection?` | 省略时复制默认选择，显式空数组时不选择任何 OI 能力，多选按[选择契约](oi-http-workspaces.md#app-selection)核验。 |
| `update_session` | `session_id, patch, expected_revision` | 调整可编辑配置，保留未提交的集合。 |
| `send_message` | `session_id, content` | 向指定会话投递，按原收件策略处理。 |
| `list_runs` | `session_id?, agent_id?, status?, cursor?` | 在可见范围筛选运行记录。 |
| `get_run` | `run_id` | 读取运行状态和获准的结果。 |
| `control_run` | `run_id, action, input?` | 按状态和权限提交停止、继续等控制，沿用宿主控制事件。受理后以实际运行状态为准。 |
| `list_events` | `agent_id?, session_id?, run_id?, cursor?, limit?` | 读取可见事件，不授予持续订阅权。 |

### 目录与插件

| Action | 参数 | RA 的处理 |
| --- | --- | --- |
| `list_tools` | `query?, toolset?, cursor?` | 查询 RA 工具目录。 |
| `list_toolsets` | `query?, cursor?` | 查询工具集。 |
| `list_workspaces` | `agent_id?, query?` | 查询 RA 侧可见的工作区。 |
| `list_capabilities` | `agent_id?, query?` | 查询 RA 获准发现的实例、项目与操作。仅返回可见范围内的引用和状态，不修改授权或选择。 |
| `list_models` | `query?` | 查询可见模型，不返回密钥。 |
| `list_plugins` | `query?` | 查询 RA 插件。 |
| `get_plugin` | `instance_id` | 读取获准的实例资料。 |
| `install_plugin` | `package, version, source` | 从受信来源安装获准的 RA 插件版本。 |
| `update_plugin` | `instance_id, patch, expected_revision` | 修改实例配置或启停状态，按操作独立授权。 |
| `refresh_catalog` | `instance_id?` | 更新 RA 候选目录。保留 Agent 默认值、Session 选择和运行中已装配的工具。 |

部署时参考[分项发布配置](../../../deploy/README.md)。通过管理 Action 指定模型时，默认模型和备选模型都要在发布者的 `models` 范围和目标 Agent 的可用范围内。`install_plugin` 只接收预先批准的来源或摘要匹配的包。当同名实例也在批准范围内且尚不存在时，安装会创建停用实例。用 `get_plugin` 读取包含设置版本的修订，再按权限调用 `update_plugin` 开启。实例开启后仍需单独授予工具使用权。

管理 OIS 的发布关系走 `loom-oi`，设备装包走 `oic`，管理项目走 `workspace`。只需要在当前 Run 使用已获准的新工具时，直接调用 `refresh_context({"scopes":["tools"]})`。`refresh_catalog` 不作为每次调用的前置步骤。

<a id="revisions"></a>

## 所有入口共用的写入规则

1. **确定主体与目标。** 宿主从可信调用上下文解析主体、委托、来源和请求 ID。OI 调用必须同时通过实例操作授权和目标 RA 的资源授权。按 Session、Run 和事件反查真实归属，查询、预览、历史、列表与游标都按当前可见范围过滤。任何入口均不返回凭据明文。[跨部署身份目标契约](../architecture/oi-integration.md#actor-identity)适用于所有受托路径，Action 参数不增加代填调用身份的入口。
2. **检查实际差异。** RA 把工具 patch、WebUI/API 变更和 HOME 文件内容解析为同一资源的变更，按字段核对。Agent 经其他 App、文件、插件或代理写回自身时仍受自改限制。不能通过创建另一个 Agent 或恢复历史把只有使用权的能力再授出去。缺少可信调用身份时拒绝管理操作。
3. **比较并提交。** 先识别同一主体与作用域内的已受理请求，重送复用结果，同键异参拒绝。新的修改请求须提供 `expected_revision`，与 OI 来源的绑定修订分别核验。过期时返回冲突，调用方重读后决定是否合并。校验失败不局部生效。有效变更、修订、审计和待发通知在同一事务保存。
4. **按修订生效。** 回执给出已提交的修订与生效时机，记录主体、目标、入口、前后修订、关联请求及可选原因。恢复生成新修订，保护当前所有者指令及授权，已失效的资源引用不能重新激活。任一 Pod 均可读回同一结果。撤权立即约束新派发，在途调用与历史按原标识核对。

<a id="migration"></a>

## 已有 Agent 与权限边界

- 停止提供官方 `creator` 模板和专用入口。旧实例保留 ID、所有者、配置、有效的显式授权、会话、历史和模板来源。名称、版本来源及旧模板标记均不参与授权。第三方版本化模板仍可提供初值。
- 未指定指令分段时用 `system_prompt` 初始化 `instructions.owner`，`instructions.self` 初始为空。已有分段按各自的编辑权限维护。
- 只有显式启用 `self_management` 才能开放自改。缺少该配置时为只读，即使历史记录中有自身工具绑定或写入授权也一样。宿主只提供 `loom.self` 的正式工具，无旧名转发。
- 插件开发与共享实例设置按各自的显式授权和工具绑定核对。加载 Agent 时不自动增删、替换绑定或扩大权限。已有能力只按[经核实的映射](oi-http-workspaces.md#service-baseline)一次性转换，历史调用按原来源追溯。
