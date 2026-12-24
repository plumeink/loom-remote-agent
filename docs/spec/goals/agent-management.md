# Agent 自我管理与通过 OI 管理 RA

所有 Agent 使用同一套运行机制。工具组合决定它能发起哪些操作，实际授权决定能操作哪些对象和字段。官方保留 `standard` 起点，第三方可提供初始化模板。创建时无需选择管理角色。

以下按[实例与操作选择目标](oi-http-workspaces.md#app-selection)描述，待实现。现行管理 Service 的实测不覆盖新目录。

## 接入时需要做什么

| 需求 | 人需要做什么 | 接入后 Agent 怎样使用 |
| --- | --- | --- |
| 了解自己 | 新建 Agent 即可 | 直接看 `self_get`，需要查可选项时用 `self_capabilities`。没有 OIS 也能自查。 |
| 允许它更新工作方法 | 在 Agent 设置里开放允许自行维护的字段，例如只勾选自写指令 | 用 `self_update` 修改自己的部分，下一 Run 自动采用。当前任务需要时可[单独刷新指令](../reference/agent-management.md#refresh-context)。无需工作区或 OI 连接。 |
| 让它管理一组 Agent | RA 部署方一次性开放所需的 `remote-agent` 成员和目标范围。在 Agent 设置里选择获准的实例或操作，可设为新会话默认值。 | Session 按原规则继承。通过 `search_tools` 查本次操作，使用实际返回的工具名。无需手填 OIS 凭据、Agent 模板、文件路径或逐项绑定 Action。 |
| 只需要交办 | 只开放指定目标的 `call_agent` | 发内容和可选的场合标识。要继续一个已知 Session，则另授 `send_message`。 |

**每种操作只给模型一条常规路径。** 修改当前 Agent 的定义只走 `loom.self`。管理其他 Agent 或 RA 运行资源走获准的 `remote-agent` 实例。28 个管理操作分别授权，按需发现。项目 Workspace 负责项目文件。`ra-home` 给确实需要按文件维护资源的人和脚本单独使用，常规 Agent 接入不装配这条路径。一次变更只提交一次。

[七项自身操作和 28 个发布成员](../reference/agent-management.md) · [生效与授权](../reference/agent-management.md#fields) · [架构与数据流](../architecture/oi-integration.md#ra-management) · [文件视图](../reference/home.md#ra-home) · [WebUI](webui.md)

## 验收

[自身与文件写入测试](../../../src/catalog/management/tests.rs)覆盖并发、恢复、旧配置和插件安装。[签名入站测试](../../../src/store/native/tests/management.rs)覆盖来源、收件、跨副本重放和权限。[组合部署联验](../../../tests/deployment_e2e.py)通过 OIS 与 Code Mode 实际调用管理 Service，模型回复由测试程序提供。[浏览器验收](../../../tests/workbench_e2e.py)覆盖新建、授权、撤权和下一轮指令。

以下场景应核对模型实际可见的工具、ToolCall、调用身份、资源修订及下一次模型输入。涉及 OI 时关联原请求和回执。

| 场景 | 必须观察到的结果 |
| --- | --- |
| 让开发助手在同一 Run 更新工作方法，再先后刷新 Skill、指令和全部范围 | 第一次没有改指令，第二次追加一条新指令，第三次不重复。第一条系统指令保持不变。工具范围未变化时原生签名不变。Skill 只带当前项目获准的摘要。下一 Run 直接使用新指令，无重复补充。 |
| 新建两个同模板的 Agent，均未连接 OIS，仅给开发助手开放 `instructions.self` | 两者都能自查。开发助手记录“用 release_id 核对发布结果”，本 Run 的基础指令不变，下一 Run 保留原所有者指令且新增内容只出现一次。另一个 Agent 没有写入口。 |
| 修改工具绑定和默认能力选择，再刷新 | 预览不落库。刷新只使用当前会话已经选择且授权有效的成员。旧会话的显式空选保留，新会话继承新默认值。已登记的调用沿原修订接续。 |
| 两个 Session、WebUI 和维护脚本都读到 r17 | 一个 Session 先提交 r18。另一个 Session、WebUI 和 `ra-home.write_file` 携带 r17 写入均冲突。任意 Pod 读回 r18，普通项目里编辑同名 YAML 不改变它。 |
| 用文件、管理 Action、恢复旧版本或创建另一个 Agent 尝试扩大授权 | 按实际发起者和差异核权。受保护字段无变化，越权请求不部分生效。合法恢复形成新修订，旧授权不复活。 |
| 同一 Agent 同时获得自改权和其他 Agent 的管理权限 | 模型工具中无旧版同义入口、默认 RA HOME 写工具或 28 项完整管理清单。给自己改指令只调用 `self_update`，用 `update_agent` 指向本身会被拒绝。跨部署同名对象按真实归属核验。 |
| 仅授权管理研究 Agent 的查询和更新，另给规则 App 一个固定交办入口 | 可按需找到研究 Agent 并更新获准字段，不能枚举其他私有会话、删除或安装插件。规则 App 无法选择其他目标。撤权后下一次派发即被拒绝。 |
| 跨 Pod 重送创建、修改与两类消息 | 同一请求只产生一份资源、一次修订或一次投递。`call_agent` 由目标选择会话，`send_message` 只到指定会话。控制请求的受理和运行终态可分别核实。 |
| 在 OI 上通过获准的 `remote-agent` 操作查目录、建会话 | `list_capabilities` 只返回获准发现的实例、项目和操作。`list_workspaces` 仍查询项目信息。`create_session` 按同一份 `selection` 选择项目与独立实例，省略和显式清空产生不同结果。网页读回一致。 |
| 不同 Agent 先后查询目录并启用测试插件 | 查询权、插件管理权、工具使用权分别验证。`refresh_catalog` 只更新候选目录。按批准范围绑定后，从真实调用读回 `E421`，[停用后禁止新派发](v1.md#agent-template-acceptance)。 |
| 加载已有 `creator` 实例和第三方模板实例，均未设置 `self_management` | 保留原 ID、独立配置、会话与历史，自身操作只读。工具绑定、旧授权、模板名、Agent 名及界面入口均不能开启自改。仅在所有者明确开启后获得指定字段写入权。 |

[已有 Agent 与权限边界](../reference/agent-management.md#migration) · [模板与工具实调](../../acceptance/agent-and-tools.md)
