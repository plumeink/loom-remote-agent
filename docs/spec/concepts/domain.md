# 领域概念

一次构建失败可以产生一个 Event。把它投给资料 Session 留档，再投给值班 Agent 排查，会产生两次独立的投递。只有排查形成一项交办，属于承接它的 Session。一个事实由此可以进入多份上下文，而每个 Run 都有唯一的归属。

| 概念 | 含义与关系 |
| --- | --- |
| Agent | 承担工作的主体。每个 Agent 有独立 spec，定义稳定 ID、名称、简介、基础 system prompt、默认模型及备选，并引用 Tool 或 Toolset。同一 Agent 可参与不同会话。 |
| Agent 自我管理 | RA 从当前 Run 绑定主体和唯一目标，按所有者允许的字段调整自己的定义。与对外管理共用资源修订。[自我管理契约](../reference/agent-management.md#self) |
| `remote-agent` OIApp | RA 对外提供的管理与投递操作集合。Service 可只发布其中一部分。操作目标、资源归属与授权由 RA 核验。[成员清单](../reference/agent-management.md#actions) |
| Agent 入口（接入目标） | RA 将可接收外部交办的逻辑入口绑定到授权范围和目标 Agent，经 OIC SDK 登记为 App 的 Action，由 OIS 发布。入口不对应某个固定 Session 或进程。[调用与投递](../architecture/oi-integration.md#inbound) |
| AgentTemplate | 插件随包提供的 Agent 定义样例。调用方选定来源和版本并指定新的 Agent ID，由宿主校验并创建可独立维护的 Agent。官方默认模板为 `standard`。模板来源仅用于追溯，权限按实际操作与目标核验。[模板和插件扩展字段](../reference/home.md#agent-templates) |
| Matter | 跨会话延续的事项。稳定标识对应长期收件和接续责任。每个活跃事项同时只绑定一个当前 Session。替换该绑定与派生历史分别办理。 |
| Session | 有序会话历史，也是可以单独收件的地址。可以独立于 Matter 存在。只接收资料的 Session 可以没有 Run。 |
| Run | 选定 Agent 在一个 Session 上的一次运行，可跨多轮推理和多个 worker。普通工具等待可以恢复原 Run。[分支接回的目标流程](../architecture/runtime.md#context-branch)允许后续 Run 接续未答问题。 |
| Goal | 为一项交办显式启用的目标，由可选的官方 Goal 插件在所属 Run 内跟进。阶段性答复之后，目标仍有可推进的工作时继续同一 Run。模型根据证据显式标记完成，Run 负责最终交付。 |
| Event | 一个发生过的事实。保存来源与必要的关联，使同一内容能被多次投递、选入多个会话或供插件观察。 |
| 来源与投递安排 | 来源提供事实。投递安排根据直接请求、时间或来源条件决定何时向哪些目标投递。Lua 规则可选择投递内容和目标。评审名称为 `EventSource`、`Dispatch`。 |
| 投递与收件 | 一次实际投递连接一个 Event 与一个目标 Agent 或 Session。目标的 Inbox 保存收件记录；是否留档、发起新工作或接续已有 Run，由消费意图和目标状态决定。评审名称为 `EventDelivery`。 |
| 工具名与目标 | 工具名说明操作，例如 `read_file`。`target` 从该操作获准的候选中指定执行位置，例如 `desk-a/loom`。模型使用这两个值，宿主保留对应的内部工具 ID 和固定来源。[调用契约](../reference/oi-http-workspaces.md#tool-exposure) |
| 工具目录修订 | 一次模型请求可检索的成员、签名、目标和固定来源。主动刷新可在原 Run 的两次 ModelCall 间更新修订。同批工具、审批及在途委托沿用各自的原修订。[刷新规则](../reference/oi-http-workspaces.md#refresh-tools) |
| ModelCall 与 ToolCall | ModelCall 关联一次推理决定、相应输入和结果。故障切换时应能追溯实际模型。每项工具执行可独立关联其请求与回执。Code Mode 的外层调用与内部子调用分别保留身份。 |
| Note | 归属一个 Session、由宿主在 HOME 保存的 Markdown 文本，有描述、正文和稳定引用 `note_ref`。Agent 可主动写 Note，超出存储阈值的工具文本也可自动保存为 Note。原回执保留预览和引用，Session 历史和结果 Event 可引用同一份原始版本。可按描述发现、按引用读全文或指定正文行。[Note 契约](../reference/contracts.md#notes) |
| Message list | 某次模型调用使用的有序输入。从当前 Session 选定的 Event、工具结果、图片等材料组装而成。需要重用的材料和版本可被引用，每次组装允许编辑和排序。 |
| Section | 由插件贡献并维护的一段系统指令，可注册、刷新和撤出。Agent 的基础指令与适用的 sections 共同形成生效的 system prompt。 |
| Branch | 子 Session 指向唯一父 Session 及已提交切点的派生关系。用子 Session ID 即可定位。后续独立负责一个 Matter 也保留来路。无需单独的 Thread、分支标识或执行器。 |
| 压缩 | 压缩产物表示一段已选历史，保留来源及覆盖范围。原调用的执行与等待仍由原 Run 承接。 |
| Tool、Toolset、Skill | Tool 是有参数与结果的可调用操作。工具集组织工具与共用说明。Skill 通过简介和按需读取正文实现渐进式披露，可由工具或插件提供。外部能力由 OI 发布。 |
| 插件包、实例、Settings、ctx | 包版本提供可安装的实现和配置声明。实例选定某一包版本，拥有自己的设置和具名资源。宿主为一次调用构造 ctx，传入身份、作用范围和已生效的配置。 |
| HOME 与资源修订 | HOME 是一个服务实例的持久目录。Agent、部署者提供的独立 Tool 和 Dispatch 等均可独立维护。一次生效修订标识通过校验的定义及其引用脚本，调用记录可据此还原执行时所用的内容。[HOME 资源规范](../reference/home.md) |

**能力装配。** Agent 绑定内置工具、独立 Tool、插件工具和 OI Service，Session 在授权范围内选取工作区与 Service。Run 固定调用依据，可在推理边界[刷新当前上下文](../reference/agent-management.md#refresh-context)。安装、授权、选择和实际可调用性分别验证。[工作区与 Service](../reference/oi-http-workspaces.md)
