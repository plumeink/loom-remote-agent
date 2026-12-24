# 多 OIS 接入、工作区管理与会话多选

本页列出部署、接入和多选的验收条件。对照[部署脚本与 Compose](../../../deploy/README.md)、[管理调用](../../../src/catalog/workspace_manager.rs)、[Run 多选](../../../src/catalog/run_selection.rs)和[主动刷新](../../../src/engine/tools/refresh.rs)核对实现。Windows 安装和多副本等已有[实测记录](../../acceptance/core-oi-results.md)。真实 Mac 和其他环境按下文分别验收。[职责边界](project.md) · [接入规范](../reference/oi-http-workspaces.md)

<a id="device-join"></a>
## 网页添加设备

官方发行版默认准备 OIS、服务器 OIC、Code Mode、默认工作区和官方插件。服务器管理员一次配置远端可达且受信的 HTTPS 入口及 WebSocket 转发。也可复用独立的 OIS，只有获得委托的连接才提供设备邀请。

验收从没有安装 OIC、没有既有身份或开发工具的 Windows x64 电脑开始。管理员在「设备与工作区」选择目标 Agent、点「添加设备」，在电脑上执行一条 PowerShell 命令。选择空目录或已有项目、确认权限后无需再访问 OIS、编辑配置、手工登记 Service 或要求模型刷新。新建 Session 可直接选择工作区，支持多选。原 Session、Agent 默认项和其他 Agent 的范围保持不变。

就绪以授权目录中确实可选、可以完成严格工具装配为准。核对所选文件、拒绝未授写入和终端、其他 Agent 无权使用、重放邀请失败、重连无重复。接入期间无需启动模型或执行一次试探性 Shell。隔离用户目录的联验和全新系统实机验收须[分别记录](../../acceptance/device-join.md)。

## 在网页管理已接入设备的应用

管理台的 Loom OI 分组提供[发现应用和我的设备](../reference/oi-http-workspaces.md#device-apps)。管理员选择 Agent 和设备后，可以搜索适配该设备的 OIApp、Bundle，核对版本、发布者与影响范围，确认安装。切换设备后不沿用上一台的清单或计划。已安装的应用显示实例、版本、可用更新和真实运行状态。

操作前须在设备上单独同意应用管理。已接入工作区的设备无需重新配对，可在本机明确委托已有的同源应用。设备上线、安装软件、向 Agent 授权使用工具分别校验。对单个应用，管理员可在一次确认中选择安装、启动并将核对过的操作授权给当前 Agent。允许仅本机运行。授权只对这个站点、设备和 Agent 生效，不能通过安装取得设备管理权限。

管理员还可在「我的设备」中把受限的 Registry 应用安装委托给对应 Agent。授权按设备、发布者和明确的免确认包名清单管理。默认关闭，清单外的同发布者应用安装前请管理员批准。受托 Agent 能在已有 Session 内完成查找、安装、启动、发布、选用、刷新和调用。只有发起安装的这一 Session 可以因该次操作自动增加选择。普通刷新不能申请权限或改变选择。

验收时从网页将一个单独的应用安装到 Windows，例如 Browser。无需预填本机目录，当前 Agent 能在新会话发现、调用已授权的操作并读取真实网页。其他 Agent 不可见。升级后再次调用，停用、移除、卸载后验证目录和旧调用的授权确实消失。还要用不同包验证同一机制。

验收覆盖现有 Windows 设备补授权、首次接入时选授权、另一个 Agent 无法跨范围管理、运行中升级 Code Mode、只读工作区 Bundle 安装和卸载、保留目录文件、离线和撤权。

## 管理员只需接入一次

| 时机 | 预期结果 |
| --- | --- |
| 部署 | OI 可独立部署。RA 发行包支持脚本手动部署和 Docker Compose 自动部署，既能组合启动所需服务，也能复用已有 OIS。重复初始化不覆盖已配对的连接、已有项目和授权。 |
| 首次打开 RA | 单机可扫描本机 OIS 并一键连接，也可直接提交 URL。组合部署使用初始化时配置的地址。受保护能力在 OIS 授权。可连接多个 OIS，默认连接只影响预选。关闭 MCP 发布不影响发现和调用。原生配对后，RA 通过内嵌 OIC SDK 与 Core 调用管理和执行 Service，已有仅限 HTTP 的配置按原绑定使用。 |
| Host 配对 | 独立 OIC 自带 `oic` 管理 App。配对时一次确认管理范围，按实际授权自动发布该 Host 的管理 Service。未获授权的 Agent 不能调用。无需另装管理应用或配置 Registry。 |
| 本机工作区 | 单机标准安装随附独立 OIC，通过工作区 Bundle 交给 Workspace OIApp 初始化本机默认项目。Host 获准发布、RA 获准消费后自动发现。重启、增加 worker 和重复同步均不增建，尊重用户后续的停用或删除。 |
| 新 Host 接入 | 「设备与工作区」按 OIS 和 Host 汇总获授权的工作区。有工作区管理入口的空 Host 可以创建第一个项目。自动接入开启时，范围内的已有项目自动出现，无需手填 Service、目录映射或另建连接。 |
| 管理项目 | 选择 Host、执行环境和 App，可查看详情、修改、启停、重试或删除。能看出哪些 App 已就绪、哪些失败、哪些 Session 正在使用。删除保留项目文件。只授予执行权限的用户或 Agent 无法管理。 |
| 增减 App | 包可复用，同机多个项目分别运行自己的实例。每个工作区只对应一份聚合执行 Service，增减 App 保持原工作区身份。允许只提供文件读取等部分能力。 |
| 发现与去重 | Host 管理、工作区管理、工作区执行入口和普通 Service 来自同一份授权目录。自动同步不会让新发现的普通 Service 直接进入对话。反复扫描、跨地址重连、多个 RA 同时接入都不复制资源。 |

## Agent 和 Session 都能多选

Agent 分别配置工作区和普通 Service 的可用范围与默认集合。工作区可选全部获授权项、指定项或禁用，普通 Service 显式开放。新 Session 可沿用默认、增减或清空任一集合。一个 Session 可以不选工作区，也可以同时使用多个工作区和多个普通 Service，无须选主工作区。已有 Session 保留自己的选择。用户要求 Agent 安装并使用新 App 时，可按预授权或一次合并确认只把获准成员加入发起 Session。Agent 的默认选择及其他 Session 保持不变。

同一操作沿用一个工具名，多个可用目标用 `target` 区分。文件、终端和 Skills 的 11 个标准工具在齐备且获准时默认可直接调用，也可经 Code Mode 调用。可选仅用 Code Mode。扩展 App 和普通 Service 默认按需搜索，Skill 正文按需读取。用户能从预览和调用记录核对每个工具属于哪个项目。Agent 可调用内置 `refresh_context({"scopes":["tools"]})`，在同一 Run 的下一次 ModelCall 发现已获准、已选用的新工具。[刷新规则](../reference/oi-http-workspaces.md#refresh-tools) · [选择与生效时机](../reference/oi-http-workspaces.md#selection) · [工具命名与调用](../reference/oi-http-workspaces.md#tool-exposure)

### 环境感知验收

同一 Agent 的两个 Session 选不同项目。收到没有附路径的邀请时，各自能从[工作区入口](../reference/oi-http-workspaces.md#environment)看出可以在哪里查找，搜索可用操作时能区分同名项目及只能经 Code Mode 使用的工具。即使宿主带入了上一次错过活动的经历，RA 也不主动遍历文件、指定检查内容或替 Agent 作出承诺。

取消选择、撤权或改绑后再搜索，已失效的目标不得作为可用入口返回。新获准成员按刷新规则进入相应 Run。比对两次模型请求，核对各自的环境摘要、工具回执和调用来源，不能把旧提示、工具搜索结果或目录命中当成已经读过的证据。

<a id="environment-targets"></a>

## 跨仓验收 · 两台 Host 各有同名工作区和 Browser

1. **准备。** 用两份独立的 OIC 配置接入同一 OIS。Host 为 `desk-a`、`desk-b`，两边工作区别名都为 `loom`，各自的 `README.md` 写入不同的临时标记。分别启动 Browser 并将服务别名都设为 `browser`。同一 Agent 的同一 Session 选择这四个目标。
2. **发现。** 核对默认指令与环境摘要合计不超过 500 个 UTF-8 字节。用 `search_tools({"query":"environment"})` 翻页找齐获准目标，按目标查询工具，核对 Host、应用和工作区。每个操作只出现一份签名。`read_file` 提供两个项目目标，`browser_navigate` 提供两个浏览器目标。没有未选项、目录正文或可调用的内部 ID。
3. **交叉执行。** 读 A 的文件，在 B 打开测试页，再读 B 的文件，在 A 打开另一页。Browser 的创建会话、开标签、导航和读取页面均指定对应目标，沿用该实例返回的会话和标签。对照实际文件标记、网页内容、请求记录、RA ToolCall、OI 回执及执行实例，逐项证明落点。只有搜索命中或模型复述不算通过。用户只说“读一下 loom 的 README”且没有其他线索时，先问清目标，不能试读任一项目。再测项目名不同、两端有同名文件、仅一台有 Browser 的情况。用全新会话重复未指定设备的请求，检查首轮及后续调用，不得凭 Browser 的位置挑选文件来源。
4. **检查各个入口。** 对比原生签名、工具搜索以及 Lua 的查询、说明、单次和并行调用。另测同一 Host 的两个 Browser 别名。缺少必填目标、未知目标、内部 ID、签名冲突或未选实例均不能触发业务调用。对 `browser_click` 核对外层 `target` 选定正确实例，`arguments.target` 仍指向所选页面上的目标按钮。
5. **刷新与撤权。** 从唯一目标可省略开始，在原 Run 加入第二个目标并刷新。下次模型请求必须显式选择，刷新与安装回执使用相同名称与目标。移除一个目标、离线或同名重建后，旧请求都不能自动转到另一实例。重新选择并新建 Run 后再核对唯一目标的行为。

[隔离联验脚本](../../../tests/environment_targets_e2e.py)在临时目录启动一份 OIS、两个独立 OIC 进程和 RA。设置 `LOOM_TEST_BIN` 指向待测 RA，传入对应平台的 OI 发行目录及 Browser、Code Mode 清单。可用隔离的 `LOOM_TEST_REDIS_URL` 或按脚本说明在本机临时启动测试服务。

```text
python tests/environment_targets_e2e.py --bundle DIR --browser BROWSER/app.yaml --code-mode CODE_MODE/app.yaml
```

默认用脚本化模型验证目录、拒绝错选、读取和浏览器操作。真实模型另加 `--live` 并通过环境提供 `DEEPSEEK_API_KEY`，双向交叉和歧义澄清单独记录。实体设备、多 OIS、刷新和同机多实例各按实际覆盖范围验收。

<a id="directory-tests"></a>

## 目标验收 · 同一会话使用共享代码与专属报告目录

这组用例验证[目录绑定](../reference/oi-http-workspaces.md#directory-binding)，需要 RA 与 OI 共同实现。已有工作区多选和文件读写的实测不覆盖这些条件。

1. **无需准备目录。** 让同一 Agent 的两个 Session 同时选用共享的 `dev` 和按 Session 分配的 `office`。浏览、选择、刷新与查询状态都不创建目录。让 Agent “读开发项目的 README，在办公项目保存 report.md”。核对模型只需工具名、目标与业务参数，无须传主机路径、身份或绑定标识。两个会话都能读同一份代码，各自只能读到自己的同名报告。
2. **多选和接续。** 在首个 Session 增选第二个按 Session 分配的工作区。两个项目的同名报告分别可读。切换 RA 副本、重连或重选原项目后仍能按原路径继续。并发首次使用只产生一份对应绑定。另测按 Agent、按用户分配，只有同一可信主体且仍获授权的调用才复用对应目录。
3. **拒绝串用。** 通过直接工具和 Code Mode 分别尝试伪造主体、复用另一绑定的路径、进程句柄、项目 Skill 引用或游标。核对越权请求均被拒绝。缺少可信证明时不得降为共享访问。撤权后旧工具和审批失效，其他已选项目仍可用。
4. **成果可找回。** 未启用 WebDAV 时可按相对路径保存和读取。启用后仅向有权者交付有效入口。入口故障时能分清文件是否已写入，不能重复写入或泄露凭据。
5. **归档可核查。** 取消选择不会归档。在发起会话预览归档范围并明确确认。回执中断后查原操作，核实原资料保留、另一会话不受影响。普通写入不能自动恢复已归档目录。显式开启空目录后同名文件不再可见，旧批准不能用于新绑定。

<a id="windows-bundle"></a>

## 跨仓验收 · 已有 Session 在同一 Run 安装并使用设备应用

1. Windows 的 OIC 已从受托邀请接入官方 OIS，允许本机指定发布者的应用管理。选择一个没有目标应用、没有选中该 Service 的已有 Session，记录设备、Agent、会话、初始选择和工作区。另保留同一 Agent 的第二个已有会话和一个未授权的 Agent。
2. 管理员在「我的设备」只对目标设备、Agent 和本机认可的发布者开放安装。将目标包名加入免确认清单。清单外的同发布者应用另测一次管理员审批后接续，未批准前不得安装。只有工作区权限的 Agent 不应出现安装工具。
3. 在原会话只发一次消息，请 Agent 在该 Windows 上安装 Browser 并打开百度。用同一个 Run 的工具记录核对实际设备、Registry 版本、摘要、安装计划、实例启动、Service 发布、授权、工具目录修订和导航。安装结果列出可用工具名、目标与修订，不返回管理凭据或内部计划。不得手动添加 Service、刷新、预装应用、补发第二条指令或使用另一个 Run 代做。
4. 通过本次安装新增的工具打开临时浏览器会话，核对最终 URL、HTTP 状态和现场页面内容，释放临时浏览器会话。旧工具回执、搜索摘要或错误页均不能证明页面已打开。原工作区、其他已有会话的选择、Agent 的默认 Service 和其他 Agent 的权限不变。
5. 用 Code Mode 等另一个独立应用复验。对同名设备、未委托发布者、同名不同摘要、权限变更、审批拒绝、发布滞后或目录冲突，确认不猜目标、不擅自扩大授权、不以新计划重试不确定的安装。网页仍可单独管理升级、停止、移除和卸载。

<a id="windows-workspace"></a>

### 同一设备可选安装工作区

独立验证工作区。Windows 上运行目标命令 `oic install ./workspace-bundle/bundle.yaml --set root=F:/Loom --set name=canfuu-windows`。核对仅有一个 `workspace-manager`，Filesystem、Shell、Skills 分别就绪。除 Host 管理 Service 外，另有工作区管理和项目执行两份发布。RA 自动同步、自动接入已开启，消费授权与 Agent 范围包含新项目。新建 Session 可直接选 `canfuu-windows`，用相对路径读写落在 `F:/Loom`。核对使用项目本身不会获得管理权。

<a id="mac-ws-01"></a>

## 跨仓验收 MAC-WS-01 · 同一台 Mac 上两个项目

1. 在真实 macOS Host `mac-a` 上运行原生 OIC 和官方工作区管理 App，关闭 MCP 发布。用 RA 发现管理 Service，分别为 `loom-one`、`loom-oi` 选择 Filesystem、Shell、Skills。两个项目复用安装包，各有独立目录、实例、工作区 ID 和聚合执行 Service。重复同步、重连后仍是一个管理入口和两个项目入口。
2. 同一 Agent 开两个 Session。S-A 选 `loom-one`，S-B 选 `loom-oi`。通过各自的 Shell 分别执行 `printf 'ONE-A\n' > result.txt` 和 `printf 'OI-B\n' > result.txt`。两边只用相对路径。
3. 两次写入均获回执后，用**文件读取 Action** 先在 S-B、再在 S-A 读取 `result.txt`。依次返回 `OI-B\n` 和 `ONE-A\n`，均以一个 LF 结尾。断开客户端后打开两个原 Session，重复读取得到相同结果。
4. 对照六次调用的 RA ToolCall、OI `call_id` 和 OIC 实际目标。它们落在同一 Host，每个项目的写读均在本项目的执行 Service 和实际目录内完成。
5. 两个项目的 `.agents/skills/workspace-check/SKILL.md` 分别含 `ONE-SKILL-A`、`OI-SKILL-B`。同一执行账户的获授用户根另放 `shared-check`。首轮请求不预载正文。分别列举后可读到本项目标记和共享包。将 S-A 的项目引用、分页游标或终端句柄交给 S-B 时应被拒绝。
6. S-C 同时选择两个项目和一个普通 Service。用 `read_file` 分别指定 `target="mac-a/loom-one"` 和 `target="mac-a/loom-oi"`，各读一次同名文件，核对结果。让普通 Service 重复发布其中一个同权限、同执行范围的实例动作。搜索与直接调用只保留工作区入口，另一实例仍独立可用。再添加第二个普通 Service。在下一 Run 用 `search_tools` 分别找到两个普通 Service 各自独有的成员，通过 `code_exec` 调用。核对两份普通 Service 的成员均未进入本轮原生工具列表。

## 还需通过的检查

| 场景 | 判据 |
| --- | --- |
| 管理与恢复 | 空 Host 创建只读项目，后加 Shell 和 Skills。重复提交或重启不会产生重复实例。部分失败可定位、重试。停用最后一个项目后仍能管理。停用插件或撤权后，专用 Service 不从普通工具入口重新出现。 |
| 默认与空选 | 同一 Agent 的新 Session 分别省略两项、只清空工作区、只清空 Service、全部清空。四种结果独立正确。修改默认不追改已有 Session。自动接入的新项目仅在授权范围内成为候选。 |
| 跨来源 | 同一 OIS 的两个地址只产生一份目录项。另一 OIS 的同名项目或同名 Service 保留独立身份。别名冲突可明确解决，原工具名不随选择顺序变化。不同权限不合并。 |
| 首次接入与隔离 | 重复初始化、重连和切换 RA Pod 不复制项目。关闭自动接入后新项目等待显式选择，授权不含新项目时不可选。仅选中工作区不能调用 Host 管理工具。 |
| 安装与恢复 | 确认后替换地址所指的包，摘要改变时旧批准失效。安装或发布回执中断时按原请求核对，已完成步骤不重做。未发布、未授权、未选用或执行器不可用时分别报告原因，刷新不补权。未核实导航结果时不得报告已打开。 |
| 刷新与在途操作 | 后台同步不改 Run。显式刷新与旧工具同批发起，再换 Pod 重试。原调用、审批、在途脚本及迟到回执保持原绑定，下一次模型调用才使用新目录。刷新失败保留原修订，撤权后立即禁止新派发。同名新实例不能顶替旧目标。 |

Windows 与 Mac 联验分别记录实测结论，包括实际打开网页和原生双项目读写。以下首轮回归用于历史对照，涉及本机执行器时仅使用隔离的历史夹具。[RA API](../../../tests/acceptance_internal_tools.py) · [托管工作区](../../../tests/acceptance_managed_workspaces.py) · [双仓联验](../../../tests/oi_managed_e2e.py) · [本机安装](../../../deploy/local-workspace/README.md)
