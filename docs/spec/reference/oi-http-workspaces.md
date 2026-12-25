# 接入 OIS、管理工作区与装配会话工具

> **实例目录协议。** 按 [OI 实例发布](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/reference/service.md#instance-publication)发现能力。RA 用[同一选择](#app-selection)生成本轮 Env，去掉 Service。下文按此目标说明装配流程。现有部署仍依赖 Service，差异及存量字段见[上线版核对](#service-baseline)。

对 `per_subject` 目录，Workspace 插件将用户和 Agent 映射到通用的 `actor1.<owner>.<actor>`，双方使用同一版本的身份契约。RA 从已绑定的 Run 取得用户、Agent 和会话，生成 Core 的 `invocation.caller` 与并列的 `session_id`。会话作用域与 Agent 身份分开。模型输入、Code Mode 子调用均不能指定调用者。提交重试仍逐项比较原始命令。跨版本要排空受影响的请求、同时更新 RA 和 OIS，再恢复工作区流量。签发域和编码见 [OI 目录身份契约](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/reference/workspace-directories.md)。该约定适用于工作区，管理 SDK 和其他应用的调用身份需分开核验。

新连接通过 HTTP 发现、配对并同步授权目录。原生绑定完成后，管理和执行请求通过[内嵌 OIC SDK 与 Core](#oi-events)送往 OIS。`transport: oi-http` 是目录适配器配置，不能据此推断实际调用走 HTTP。[按应用或设备选择](#selection) · [远程装包](#package-manager) · [显式刷新](#refresh-tools) · [升级核对](#service-baseline) · [目标与验收](../goals/oi-http-workspaces.md)

<a id="device-join"></a>
## 管理员添加设备

1. 官方插件启用且连接已绑定时，管理员对 `POST /api/agents/{id}/device-invitations` 提交空对象。目标 Agent 必须归当前所有者且允许自动接入。仅使用部署方指定的 OIS 和下载地址，不信任浏览器传入的目标地址。
2. 返回 `host_id`、`instance_id`、`expires_at` 和一条 Windows PowerShell 命令。邀请仅用于此次设备接入，禁止记录到聊天、日志和长期配置。安装包按签发时指定的 SHA-256 校验。设备通过 HTTPS/WSS 对接 OIS，回环开发允许 HTTP。
3. 设备在本地确认范围后，OIS 发布获授的项目执行能力，后台发现任务更新已有授权目录。按所有者和 Agent 的稳定标识核对受托对象，再取工作区策略与当前 Session 的交集。没有管理授权时仍能选用项目执行能力。
4. `GET /api/agents/{id}/device-invitations/{host_id}` 读取该 Agent 的工作区目录。仅当匹配绑定的 OIS 和 Host 且可装配时才返回 `ready` 与 `workspace`。等待和错误状态不能作为授权成功。签发与查询均不创建会话或调用模型。

[部署条件和手工验收](../../../deploy/README.md) · [Windows 隔离验收](../../../tests/device_join_windows.py) · [网页操作断言](../../../tests/device_join_windows.cjs)

<a id="device-apps"></a>
## 发现应用和我的设备

管理员通过左下角齿轮进入 **Loom OI** 分组。两个页面沿用设备邀请的官方 OIS 连接、所有者、Agent 和自动接入策略。这里仅显示该 Agent 经受托邀请接入的设备。一个普通工作区的可见性不代表其 Host 同意管理。整个流程无需创建 Session 或让模型调用工具。

1. **我的设备**（`/webui/#view=devices`）选择 Agent 和目标设备。新设备在 Registry 接入命令中可选应用管理。现有 Windows 设备可复制网页命令，在设备上核对 OIS 和设备身份，确认发布者、需要委托的本地包完整列表（如 `bundle:workspace,code-mode`）及可选只读目录。命令下载并核验站点发布的 Windows 安装包，重启 OIC。重新检查后生效。未授权、已离线、没有已登记设备分别提示下一步。
2. **发现应用**（`/webui/#view=discover`）从所选设备的自动 Registry 分页读取可见版本，按设备平台、架构和发布状态筛选。不同类型或发布者的同名包各自展示。未经本机允许的发布者只能浏览。选定版本后预览下载摘要、应用、操作和实例。单包可只安装。选择「安装后启动实例」时，预览列明目标设备、实例、允许自动发布的操作及拟授予选定 Agent 的范围。可以只启动而不授权给 Agent。补授需核对批准范围，不能从启动决定推断消费权。变更任一选择会使旧预览失效。工作区 Bundle 须填写本机已批准的准确目录，只授权文件读取。
3. **我的设备**核对安装版本、实例就绪与登记状态。升级在确认前列出要暂停和重启的实例。先停止、移除引用实例再卸载，涉及管理实例时逐个列出会一并移除的子实例，确认的修订不匹配则重新核对。移除保留工作区文件，卸载 Bundle 后列出保留的成员包。实例的就绪、发布和 Agent 可用状态分别显示。升级沿用原有范围，新增操作不自动获得授权。
4. 修改或撤销委托在设备上完成，见 [OIC 本机命令](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/reference/cli.md#app-management)。本机未同意的权限扩大、其他来源的包或其他所有者的实例不能通过该网页操作。

`GET /api/agents/{id}/device-apps` 读取设备清单。操作使用 `POST /api/agents/{id}/device-apps/{channel}/{action}`，正文为操作参数。只接受查询、安装计划与提交、升级、卸载、启动、停止、移除这组操作。RA 依据认证身份生成受托对象并核对 OIS 实例。网页不能提交 OIS 地址、连接、凭据或受托对象。RA 只投影展示所需的返回字段。安装及升级预览均指定版本和 SHA-256，安装按原计划提交。切换设备会丢弃旧响应，不自动重放变更请求。

单包启动预览列明实例、拟自动发布的成员和授权影响。只原样提交 OIS 返回的不透明 `plan_id`。网页管理 API 仅允许管理员调用。Agent 使用下述受限安装工具。RA 仅对本站官方 OIS 的认证目录识别 `metadata.device_app`，核对邀请受托对象、Host、通道、应用实例、发布者、包名、操作与修订。使用统一的实例选择和调用前复核，不写永久 Toolset 通配授权，不把设备应用当成工作区。即使另一 Agent 获得同名工具或工具集授权也不能越过邀请边界。

变更后立即刷新这个连接的共享目录，等待登记和发布传播。返回 `refresh` 为 `ready` 表示已在所选 Agent 的可用能力中核对实例，`synced` 表示目录已同步，`pending` 表示设备操作已提交但尚未核实目录，后续沿用周期同步。列表中的 `agent_available` 只反映当前 Agent 可选范围。新会话按默认选择装配，显式限定的会话不自动扩权。已运行的回合保留快照，旧授权撤销后拒绝调用。

升级已有站点时先更新 OIS 及带 Registry 接入清单的 Windows 客户端分发包，更新 RA 配置的下载摘要。新增资源改变了官方 WebUI 清单，按[发布与就绪检查](../goals/webui.md#webui-release)显式切换插件到 `1.17.0`，保留原启用状态与访问范围。

[Windows 联验脚本](../../../tests/device_apps_windows.py)使用临时目录、回环 HTTPS/WSS、本机 RA、OIS、Registry 和独立 OIC 配置。传入 `--bin`（含三个可执行文件）、`--registry`（Registry 的 app.yaml）、`--publisher`、两个 `--catalog`（含 manifest.json 和对应发行包）、`--browser`。需要 Node、Playwright 和 Chromium。另用 `node tests/device_apps_browser.cjs` 验证切换、过期响应和非管理员视图。

<a id="connection"></a>

## 首次接入与多个 OIS

1. 单机管理员登录后，RA 后台检查已知回环地址、默认端口 25100、示例端口 25220 和宿主指定的 `LOOM_OI_LOCAL_URL`。打开「OI 连接」也可手动重查。通过 `/.well-known/loom-oi` 的协议和稳定实例 ID 识别新版 OIS，页面仅向管理员提供连接操作。组合部署使用初始化时配置的 OIS 地址，不以各 Pod 的回环地址识别 Host。
2. 「连接 Loom OI」只提交 OIS 的 URL。RA 按 OIS 的稳定 `instance_id` 识别逻辑部署，为每个消费身份独立同步获授的实例与成员。公开能力按公开范围使用。受保护成员由管理员在 OIS 确认验证码和范围，RA 后台保管消费凭据。两站管理令牌各留本站。
3. 一个 Agent 可关联多个 OIS。默认连接只影响向导预选。按[同一能力选择器](#app-selection)跨 OIS 和设备多选，不能合并不同凭据的权限。

管理 API 为 `GET /api/oi/local`、`POST /api/oi/connect`（`{url}`，主动授权可附 `authorize:true`）和 `POST /api/oi/pairings/{pairing_id}/complete`。每次调用都固定 OIS 实例和 Action 来源。远端配对须使用 HTTPS，本机可用回环 HTTP。更换地址先核对 OIS 身份，不得把历史选择迁给同名实例。

<a id="catalog"></a>

## 两个插件共用一份实例目录

`internal-tools` 负责按受信连接同步实例、成员签名、来源、资源范围、授权和修订，处理鉴权与调用适配。`workspace` 在这份目录中解释工作区契约，仅向获准的管理入口查询项目详情。两个插件都不在 RA 建立第二份发布对象。OI 单独运行也可以恢复实例、自动发布和核验授权。

| 目录中的用途 | RA 如何装配 |
| --- | --- |
| `loom.oic.v1` | 内置 `oic` 管理实例。设备上线后独立核对安装、升级等管理委托。 |
| `loom.workspace.manager.v1` | 受信 Workspace 管理 App。即使项目为空也可按授权列举和创建项目。 |
| `loom.workspace.v1` | 按项目身份与管理记录关联，把绑定的实际成员作为同一个项目展示。仅有执行权时也能选用项目。项目管理操作单独授权。 |
| 普通 App 实例 | 逐实例列出实际获授的操作，保留 Host、实例与具体来源。不得把同一包下不同实例合并成一个选择。 |

- **验证。** 插件核对 OIS 身份、获准发布者、能力声明、成员签名及绑定。名称前缀和文件工具组合不能证明项目身份。已知项目声明缺失、冲突或插件未启用时，保留禁用原因，绝不将其内部专用实例改作独立入口。
- **同步。** 首次连接、登记变更、周期和手动刷新复用同一流程。按连接及消费身份取完整分页，按修订更新，旧响应不得覆盖新状态。同步失败标记过期，明确撤权立即生效。无法核实权限或来源时拒绝派发。
- **控制。** 自动发现、管理入口显示和允许选择相互独立。接入新实例只更新候选。开启管理页不增授管理权，关闭插件不卸载实例。没有工作区也能单独使用获准的普通 App。

<a id="management"></a>

## 工作区管理

「设备与工作区」与「Agent」「OI 连接」同级。连接页负责连接和授权，工作区页按 OIS 和 Host 汇总获准查看的项目。页面显示名称、稳定别名、环境、所选 App、实例状态、可用成员、执行绑定和故障原因，并以 RA 持有的选择列出当前账号有权查看的关联 Session。管理数据来自 OI，RA 只保存连接配置、选择、别名和可刷新的视图。

| 管理意图 | Workspace 管理 Action | RA 处理 |
| --- | --- | --- |
| 浏览与诊断 | `list_workspaces(cursor, limit)`、`get_workspace(workspace_id)` | 分页合并项目状态，区分期望状态、实际实例和执行发布。 |
| 选择环境和 App | `list_available_apps(environment)` | 展示当前环境可用的已装包和配置项。缺包可由 Host 管理员本机安装，或经获准的 [设备管理 App](#package-manager) 补齐，完成后刷新候选。 |
| 创建或修改 | `create_workspace(name, environment, apps)`、`update_workspace(workspace_id, revision, changes)` | 提交定义或增减 App。过期修订须刷新后确认。按请求身份查回进度，避免超时后重复创建。 |
| 启停、恢复或删除 | `start_workspace(workspace_id)`、`stop_workspace(workspace_id)`、`delete_workspace(workspace_id)` | 失败时显示具体实例和重试入口。停止后可用原 ID 恢复。删除前展示关联 Session，删除不删项目文件或共享包。 |

管理操作交给 Host 上的官方 `workspace` OIApp。[管理调用](../../../src/catalog/workspace_manager.rs)与工具调用共用[来源和传输选择](#oi-events)，回执按管理请求归位。管理 App 保存项目定义和期望状态，按项目请求 OIC 配置、启动和登记独立实例。管理 App 维护项目与实际成员的关联。OIS 核验登记、成员绑定和发布范围，管理与执行分别授权。改名、启停和增减 App 沿用原工作区 ID，删除后同名重建取得新 ID。RA 不持有可独立改写的第二份定义。

管理页可见准备中、部分可用、已停止、离线和失败的项目。新 Session 只能选具有获授权可用成员的工作区。部分可用时仅装配有效成员，标出其余成员的状态。已有 Session 保留失效选择和原因，其他项目及历史仍可访问。即使全部工作区离线，也能继续纯对话。关闭页面、取消选择或停用 RA 插件不停止 Host 实例。

<a id="package-manager"></a>

## 通过设备管理 App 安装并使用应用

独立 OIC 由宿主和内置 `oic` 管理 App 组成。配对时确认可远程管理的范围，OIS 核验登记并自动发布受保护的管理成员。只批准上线不开放安装权。设备管理、项目管理与项目执行分别授权，仅会话已选且获准的成员可供 Agent 使用。RA 不下载包或执行安装。

**首次接入时的选择。** 设备配对批准的管理调用方可以是 RA 的受限消费身份。RA 另按本地授权，核对 OIS、Host 身份和宿主内置成员。配置设备接入时，有权者可同时指定管理 Agent、获准的管理成员及适用会话，或沿用已有的匹配策略。RA 在发布可见后按这份决定落实允许范围与选择。它只影响明确指定的对象，不能因为普通 App 与设备同名就自动选中。若仅授予 RA 连接权限，Agent 仍不可管理；若只批准 Agent 可用但未选择会话，应提示在目标会话启用，刷新不能补此项。

| 步骤 | 调用与判据 |
| --- | --- |
| 定位 | Agent 用 `search_tools` 找到已选 Host 的管理成员，通过 `code_exec` 调用 `get_host`、`list_apps`、`list_instances`，核对主机、包和已有实例。此处和下文列的是 OI Action，模型按返回的工具名和目标调用，例如 `oic_get_host`。 |
| 预览 | 对可信 HTTPS 发布地址直接调用 `plan_install`。无需 Registry。需要按名称检索时，才按授权使用 `add_registry`、`search_packages`。 |
| 确认 | 计划列明目标 Host、来源、平台、版本、产物摘要、实例、待发布成员及拟授权的调用身份。RA 同时展示受影响的 Agent、Session 和工具别名。已有授权覆盖时直接执行。否则由有权者一次确认本次所需变更，各方仍独立核验。缺少授权时报告未满足的条件。 |
| 安装与启动 | 调用 `install_app(plan_id)`。安装并使用的计划已包含创建或复用实例、启动与登记，逐项核对结果即可。只装包时不启动，后续可按需调用 `create_instance`、`start_instance`。计划、产物或授权范围改变时重新核对，旧批准不能用于不同内容。结果不明时按原请求查进度，重试复用已完成步骤。 |
| 自动发布 | OIC 上报真实实例、成员与就绪状态。OIS 核对可信来源、声明和允许发布范围后更新目录。安装成功不证明已发布，发布不授予消费权。断线或停用时撤下可用状态，不改指其他实例。 |
| 在当前会话使用 | 针对“安装并使用”的明确请求，按预授权或本次确认，OIS 授予相应消费范围，RA 将获准成员加入该 Agent 的允许范围，仅自动选入发起 Session。不得改变默认选择或其他 Session。单纯安装、发布或发现不会自动选中。随后由 Agent 调用 [`refresh_context({"scopes":["tools"]})`](#refresh-tools)。 |

安装和实例契约由 `loom-oi/docs/spec/reference/packages.md` 维护。[Windows 安装 Browser 验收](../goals/oi-http-workspaces.md#windows-bundle)

<a id="app-selection"></a>
<a id="selection"></a>

## Agent 和 Session 共用一份选择语义

### 选择接口

1. 读 `GET /api/agents/{id}/capabilities`。管理员编辑允许范围时用 `?all=true` 读取上游已授予的候选。列表把工作区项目和普通实例分成 `kind=workspace` 与 `kind=app`。切换分组无需再发现或保存。
2. 将每行的 `ref` 和所选 `actions[].id` 原样提交。整项写作 `{"ref":"…"}`，逐项写作 `{"ref":"…","actions":["…"]}`。不要用名称、Host 或 `target` 拼接 ID。`whole=false` 表示仅能选指定成员。
3. 编辑 Agent 的 `allowed_selection` 与 `default_selection`。编辑 Session 只提交 `selection` 与并发校验字段。对指定会话用 `POST /api/agents/{id}/tools/preview` 和 `session_id` 检查可用工具。没有单独的 Env 配置和 Service 名单。
4. 设备管理员选择启动单包实例时，预览中的 `grant` 由独立勾选决定，默认关闭。受托安装工具按已核验的设备及包授权请求使用权。模型和网页都不能改写受托主体。

### 用户选择什么

一个 Agent 可用多套 OIS 上的多个实例和项目。Agent 编辑页分别设置**允许范围**和**新会话默认启用**，新建与编辑 Session 使用同一选择器，仅展示可选范围以及已失效的原选择。三个位置使用同一种选择格式，各自保存自己的值。

| 浏览方式 | 分组顺序 | 例子 |
| --- | --- | --- |
| 按应用（默认） | 应用 → 设备 → 实例或项目 → Action | Browser 下选 Windows 的工作浏览器，Workspace 下选 Linux 的 Loom 项目 |
| 按设备 | 设备 → 应用 → 实例或项目 → Action | Windows 下选工作浏览器，Linux 下选 Loom 项目 |

- 搜索匹配 App、Host、实例、项目和操作名。切换视图、折叠、过滤或换页都只改变展示。两视图按同一个稳定引用回显选择、部分选中和失效原因，保留未显示的勾选。重名时展示所属 OIS、设备和可辨认的实例信息。
- 包名、设备名、搜索结果都只是分组。勾选对象须落到具体项目或实例。即使提供批量勾选，也只展开为这次确认的对象，后接入的同类实例不因此入选。同机多个 Browser 也要能逐个选择。
- 每个 Workspace 项目作为一行与普通实例同级。展开按该项目的有效操作选用，不重复列出专用的 Filesystem、Shell 或 Skills 实例。管理 Workspace、安装应用和使用项目各自核权。
- **整项选择**跟随这个实例或项目内今后符合授权和策略的新成员。**逐项选择**只包含明确指定的 Action，即使当时勾完全部 Action 仍保留逐项语义。两种模式都不得隐含订阅、设备管理或未授予的权限。

### 保存和生效

逻辑字段 `selection` 是一组稳定对象引用与操作范围。实例引用限定 OIS、Host、通道和实例，项目引用限定 OIS、受信管理来源和工作区 ID。操作范围取整项或明确的成员引用集合。工作区成员还要核对其绑定的执行实例、资源范围与操作。显示名、列表位置、包版本、`target` 和 worker 进程号均不能充当引用。绑定修订用于校验，不能以修订名替代主体或身份。

| 时机 | 保存什么 | 影响范围 |
| --- | --- | --- |
| 编辑 Agent | 允许范围、默认选择 | 默认必须在允许范围内。调整默认值只影响以后新建的会话。收紧范围立即阻断被移除的操作。 |
| 创建 Session | 省略 `selection` 时复制当时默认值，显式 `[]` 为空，非空时核对每一项 | 会话没有外部能力时仍可对话并使用另获准的 RA 工具。 |
| 修改 Session | 省略时保持原值，提交时带预期修订并替换完整选择 | 版本冲突先重读。新增项越权、不可用或身份不明时拒绝整次变更。失效旧项可移除，不自动替换。 |
| 开始 Run | 固定本次选择、实际获授成员、资源范围及绑定修订 | 后续增授、安装和改选等到下一 Run 或[显式刷新](#refresh-tools)。撤权和失效对下一次派发立即生效。 |

例如，Windows 上两个 Browser 的包相同、实例不同。Agent 只允许第一个实例的导航，Session 对它只能选导航，无法设为整实例或选用第二个实例。若权限后来扩大，原来的单项选择保持不变。

一次选择可以跨设备和 OIS。计算交集时先在同一受信连接和身份下展开每一项，再合并可用结果，不能把不同凭据的授权拼成更大权限。保存时检查范围包含关系，有限成员列表不能被改写成可随未来扩展的整项授权。已有额外的安装委托只按[安装并使用](#package-manager)的明确批准变更发起会话。

### 用同一个选择核对两种视图

按应用只勾 Windows 上的 Browser，再按设备只勾 Linux 上 Loom 项目的 `read_file`。切回应用视图，Browser 仍选中 Windows 实例，Workspace 下 Linux 的 Loom 显示部分选中。Windows 的同名 Loom 和 Linux 的 Browser 都未选中。新建会话复制此默认值后，Agent 改默认不改变该会话。撤掉 Linux 读取权，该操作不能转给 Windows。完整[验收](../goals/oi-http-workspaces.md#app-selection)还要覆盖过滤、分页、审批与重连。

<a id="environment"></a>

## 当前环境中可核对的入口

1. **来源。** 用同一目录修订下的 OI 授权 ∩ Agent 允许范围 ∩ Session 选择 ∩ 当前可用成员，按实际执行范围得到可用操作，再按目标汇总。本轮 Env 只描述 OI 入口，不分配独立 ID，不建表，也不提供 Env 增删改或授权接口。每项含 `target`、`kind`（`workspace` 或 `app`），可附 `host`、`host_name`、`host_os` 以及项目别名或实例提示。设备标签只作辨认。项目可说明目录共享范围与绑定修订。没有有效项时省略摘要。保存 ModelCall 输入和工具绑定便于追溯，不能将旧快照当作新授权。
2. **首轮提示。** [默认指令](agent-management.md#self)与环境摘要合计最多 500 个 UTF-8 字节。目录放不下时先省略展示信息、只列目标，仍超限时只给目标总数。保留按需查询入口。预算不裁剪工具签名或授权范围。摘要不带主机路径、凭据、内部工具 ID、文件清单或正文。生成摘要不触发设备扫描、项目读取或目录分配。
3. **查详情。** 调用 `search_tools({"query":"environment"})` 查看环境，按 `next_offset` 传入 `offset` 翻页。再按目标或名称查具体签名，例如 `search_tools({"query":"desk-b/browser"})`。已知可用操作时可直接调用。查询只返回本轮目录与实时授权、选择和绑定仍一致的成员。获准[刷新](#refresh-tools)后按新目录查询，保留此前的提示和回执。发现入口、列出文件和读到正文是三种不同的证据。分支私下推演沿用自己的只读边界。

One 可以从经历、当前认知和 Matter 提出待确认的问题。RA 不给具体经历预设查询或动作。若有几个项目都可能相关，需要再核对当前证据。未选、操作受限或找不到材料时保留未知，回忆中的来源不能替代本次权限与读取。

<a id="directory-binding"></a>

## 项目目录与身份绑定（目标，待实现与联验）

工作区管理页按官方 `workspace` App 的声明展示共享或按主体分配的策略、当前可用成员和可选 WebDAV 状态。默认共享，按主体分配时可以选择 Session、Agent 或用户。管理员修改策略须预览受影响的绑定和资料，旧审批与在途操作不能改指新目录。OIC 上的工作区维护实际目录，RA 只保存选择、调用依据和回执。分配新目录不增加项目、实例或工具集。

**Agent 如何工作。** 在工具说明和预览里用“项目共享”“本会话专用”“该 Agent 共用”或“该用户共用”提示文件可见范围，并列出可用别名。举例说，用 `read_file` 选择 `target="desk/dev"` 读共享代码，用 `write_file` 选择 `target="desk/office"` 并以相对路径 `report.md` 保存本会话的结果。模型无需先调用分配工具、选择物理路径或填写身份。浏览候选、刷新、搜索工具或检查目录状态都不建目录。实际需要目录的获准操作由 OI 按策略解析或分配，成功回执给出项目别名、相对路径与实际结果。缺少权限、主体不可核实或已归档时说明原因和允许的下一步，不写到其他项目、共享根或 RA 本机。

**可信主体与范围。** 各工作区独立核对本次目标。RA 从受信的所有者、Agent 和 Session 记录取得策略要求的主体证明，绑定本次调用与目标，交由 OI 核验。区分颁发方、租户、主体类型与稳定标识，换副本保持不变。按 Session 分配时，[实际调用者](../architecture/oi-integration.md#actor-identity)仍是 Agent。模型参数、浏览器会话号、会话标题和来源消息作者均不能充当证明。直接工具和 Code Mode 子调用执行相同校验。

**重试与恢复。** RA 在调用记录中保留原 OIS、工作区、主体范围、返回的 `binding_id` 和相关修订。不同目录可以共用工具名，每个目标仍独立核验绑定和权限。首次分配回执丢失时按原请求查证，不能重放结果未知的文件写入。绑定引用本身不授予访问权。

**查看、归档和交付。** 项目绑定的可选成员沿用[扩展工具的按需发现](#tool-exposure)，不增加默认 11 个标准工具。用 `directory_info` 查看当前目录。关闭会话、移除选择与清理 Run 都不触发归档。只有获准的 `archive_directory` 能在预览影响范围并明确确认后归档，保留内容，回执不明先查原操作。归档后写入不能隐式复活目录，需要继续时显式使用获准的 `start_directory` 开启空目录。旧句柄和批准不能继承到新绑定。WebDAV 可选，仅向获授权者提供当前绑定的访问入口。未配置时仍能用文件工具完成任务，访问入口异常时分别报告文件结果与链接状态，禁止返回凭据或把链接当作授权。

### 在已有会话委托安装设备应用

「我的设备」中的管理员授权只影响当前 Agent。通过带预期修订的 Agent PATCH 保存 `grants.device_apps`，键为已接入的设备通道 ID，值为 `{"publisher":"lab","packages":["viewer"]}`。删除键撤销该设备的安装委托。未配置时隐藏工具，也不能通过自行修改工具、获取工作区或连接 OIS 获得此权限。设备本地许可和现有 Agent 授权仍是独立的上限。更换发布者、其他设备、新的管理操作都不能继承已有权限。

- `device_apps` 是按上述委托装配的直接工具。参数为 `action`（`search` 或 `install`）、可选的 `host`、`app` 与 `version`。只授权一台设备时可以省略目标。若有多个委托，即使其中仅一台在线也需要准确指定。仅在调用时按实际受托身份查设备与 Registry，不在启动时扫描设备。只支持本机允许的单个 Registry 应用，不接受任意下载地址、凭据、配置、实例来源、Bundle、升级或卸载。
- 查找过滤已弃用和未委托的发布者。安装单独发起，核对精确包名、版本及摘要。未指定版本时选数值最大的稳定三段版本，冲突时停止。设备计划固定目标实例和预期自动发布的操作。在同一 ToolCall 保存原计划和授权范围，不接受模型提供的计划或授权数据。包名逐项匹配，空清单表示每次审批。清单外同一发布者的安装使用原 Run 的管理员审批和接续机制。提交前复查 Agent 修订、有效委托与设备归属。恢复只沿用原计划。
- OIC 完成安装、OIS 自动发布后，通过刚同步的授权目录复核设备、实例、发布者、包、完整操作集合及修订。只在这次授权下加入发起 Session，复用工具刷新，在同一事务中保存 Session 的新增选择、该 Run 的绑定、修订与回执。若 Agent 或选择并发变化则不提交。设备端成功、目录未就绪或本地事务失败时分开报告，不因未选中而另做一次安装。
- 安装回执的 `tools[]` 按[同一目录](#tool-exposure)给出 `action`、模型工具名 `name` 和 `target`。从同一个 Run 的下一次推理开始，按该名称和目标查找、调用。新装的 Browser 与已有 Browser 共享操作名时，须明确选择目标。既有的模型请求、其他 Session 的选择和 Agent 默认值不变。普通 `refresh_context` 的权限不变。管理员撤销安装委托只关闭后续的安装入口，已发布应用仍按设备实例的授权和停用流程管理。

[Windows 隔离联测](../../../tests/device_apps_windows.py) 加 `--agent` 后使用脚本化模型、真实 Registry、RA、OIS 和独立 OIC。验证免确认与审批、旧会话隔离和原 Run 刷新。真实模型另按[已有 Session 验收](../goals/oi-http-workspaces.md#windows-bundle)核对同一 Run 的实际页面回执。

<a id="refresh-tools"></a>

## 在当前 Run 刷新工具

[`self_update`](agent-management.md#fields) 修改默认选择时，已有 Session 的选择保持原值。`remote-agent` 的 `refresh_catalog` 只更新 RA 候选目录。项目工作区不包含 RA 配置，`ra-home` 作为独立的[文件维护入口](home.md#ra-home)按需使用。

[`refresh_context`](agent-management.md#refresh-context) 的 `tools` 范围只更新当前 Run 的可用工具目录，不申请授权、不替用户选择实例或工作区，也不提交 HOME 配置。后台自动同步只更新候选目录。

1. **核对范围。** 重新读取已配对 OIS 的有效发布，将当前消费授权、Agent 允许范围、Session 已选项与可用成员取交集。仅有安装权、未获使用权或未选用均不能激活。按下文的来源规则去重，有冲突时报告并保留原名，不把同名成员改指其他实例。
2. **在模型调用之间切换。** RA 按原调用标识在同一事务保存新目录修订和刷新回执，返回修订及新增、失效和受阻项。重复请求复用原回执，迟到的刷新不得覆盖较新的结果。下一次 ModelCall 起使用新修订，无需开启新 Run。没有变化时复用原修订。读取不全或刷新失败时保留原目录，已知撤权立即生效，无法核实当前权限时拒绝派发。
3. **同步调用方式。** 下一次 ModelCall 同步更新原生 `tools[]`、`search_tools` 和 Code Mode 的名称、参数签名及可选目标。例如新增第二个提供 `read_file` 的工作区后，该操作仍只有一份签名，`target` 变为必填。刷新回执的 `added` 和 `removed` 汇总变更涉及的名称，`added_routes` 和 `removed_routes` 列出每个变更的 `name` 与 `target`。原有同名目标被替换时拒绝改派，不能把原来省略目标的调用转给另一处。仅限 Code Mode 的工具仍需执行器。
4. **保留原请求。** 与刷新同一模型响应发出的其他调用、已登记的审批、在途脚本及其子调用、重试和迟到回执都沿用各自的原目录与绑定。换 Pod 也按已保存修订接续。刷新不扩展旧委托或复用旧批准。每次新派发仍复核当前授权、选择和来源，失效则拒绝。

<a id="tool-exposure"></a>

## 工具命名、发现与去重

RA 在同一份授权目录上生成模型工具名和可选目标。原生函数、`search_tools`、Lua 的 `tools.search`、`tools.describe`、`tools.call`、`tools.parallel` 以及刷新与安装回执共用这套名称和签名。WebUI 和审计可以进一步核对绑定。

1. **分辨来源。** 只有同一 OIS、Host、通道、App 实例、底层 Action、执行范围且有效权限等价的成员才合并。执行范围包含工作区及其实际绑定。凭据、身份或参数限制带来不同权限时分别保留，不能把权限取并集。无法证明等价时分别保留。相同包名、路径、成员名或参数签名都不足以去重。
2. **选择入口。** 已选项目与独立实例同时提供同一能力时，仅在真实来源、权限和资源范围等价时去重，优先使用项目入口并保留候选记录。未选择该项目时不压掉另有授权的独立实例。绑定失效不能改走另一入口。
3. **生成名称。** 每种操作只用一个 `snake_case` 名称。工作区、Host、App 实例别名只用于区分目标，不拼入工具名。同名 OI 操作的底层 Action、输入 Schema 与直接调用方式一致时，才可共用一份签名，分别保留各个来源与权限。签名不兼容、不同能力意外重名或同一目标仍指向多个位置时报告冲突，不按顺序选取，也不自动加编号。
4. **固定来源。** RA 在本次 ModelCall 和父委托中保留名称、目标到内部工具 ID 和受信来源的映射。配置、管理、审批、恢复和审计均沿用可核对真实来源与执行范围的内部 ID。模型只能按目录给出的调用名使用工具。内部 ID、旧的转义名和工作区前缀名都不是备用入口。

| 工具来源 | 名称和默认使用方式 |
| --- | --- |
| RA 内置工具 | `ask_user`、`self_get`、`device_apps` 等按各自权限和入口装配。设备安装管理仍用 `device_apps` 的 `host` 指定设备。 |
| 所选工作区的标准操作 | 用 `read_file`、`exec_command` 等标准名。获授且可用时默认进入原生 `tools[]`，也可在 Lua 调用。可配置为仅 Code Mode。 |
| 工作区扩展、普通 App 和另授的管理成员 | 按稳定的 App 标识（优先采用包名）和实际发布的 Action 名组成 `{app}_{action}`，如 `browser_navigate`。默认通过 `search_tools` 发现，经 `code_exec` 调用。 |
| 发现与编排 | `search_tools`、`refresh_context` 在 RA 处理。`code_exec` 绑定获准的 Code Mode 执行入口。 |

标准成员包括文件操作 `list_directory`、`find_files`、`search_content`、`read_file`、`write_file`、`edit_file`、`view_image`，终端操作 `exec_command`、`write_stdin` 和 `list_skills`、`read_skill`。配齐时每个工作区有 11 个标准成员。只读项目或只装其他兼容 App 的项目同样可以选用。按实际授权和调用模式装配，不能为缺失成员生成占位工具。

### 选择具体目标

从操作的参数签名中原样选取 `target`，形如 `host/alias`。工作区使用项目别名，普通应用使用实例别名。跨 OIS 或同一设备出现冲突时，需先明确唯一别名，未消歧前拒绝派发。目标以目录返回值为准，不从显示名、内部 ID 或操作系统推算。只有一个确定目标且签名未要求时可以省略。存在多个目标时必须指定，即使只想读文件。如果用户和会话上文都未明确目标，且多个目标符合，先询问用户。文件名、候选顺序、操作系统或其他工具的安装位置都不能单独作为选择依据，列目录和试读也算访问。模型负责判断用户意图，运行时强制核验目标值和授权。未列出的值、空值、歧义或必填缺失都在派发前拒绝。撤权或离线不能让旧的多目标调用自动改投剩余实例。

同名项目可以分别是 `desk-a/loom` 和 `desk-b/loom`。同一台机器上的两个 Browser 可以分别是 `desk-a/work` 和 `desk-a/personal`。用同一个工具名调用不同项目时，只改目标即可。

```json
{"target":"desk-a/loom","path":"README.md"}
```

```lua
return tools.call("read_file", {target="desk-b/loom", path="README.md"})
```

RA 解析目标时用 `TARGET_REQUIRED` 提示必填项缺失，用 `INVALID_TARGET` 提示目标无效。`target` 属于 RA 调用层。RA 先按名称与目标解析并核权，再移除外层目标，将业务参数交给原绑定。业务本身有 `target`，或签名对整个参数对象有约束而不能直接增加字段时，按返回的签名把**全部**原参数放入 `arguments`。不得混用两种形状。即使外层目标可省，包装形式中的 `arguments` 仍须提供。

例如，调用 `browser_click` 时，外层 `target` 指定浏览器实例，`arguments.target` 是来自该实例页面快照的控件引用。浏览器只收到 `arguments` 内的对象。

```json
{
  "target": "desk-a/work",
  "arguments": {
    "session_id": "s_demo",
    "tab_id": "t_report",
    "target": {"kind": "ref", "snapshot_id": "snap_form", "ref": "submit_btn"}
  }
}
```

### 查询工具

多步任务优先用一个 App 名或工具组名查一次，避免同时提交多种改写。先查能同时匹配全部词的单项操作。若有匹配，翻页只在这些结果中进行。`environment` 保留独立的目标目录语义。

若多词查询没有完整匹配，只在授权复核后的同一目标、同一工具组内寻找相关操作。明确的目标路径和可辨认的主机、系统、App 与组名用于限定范围。剩余关键词须在操作名和说明中至少命中两个不同词，且至少两个操作有命中。按组覆盖的词数、操作命中词数降序排列，同分按公开名称排序。明确点名 App 或组时，组内其他操作可排在后面。该页带 `related:true`，模型仍需读签名判断操作是否适用。例如查询 `calendar reserve cancel` 可以同时发现预订、取消两个操作。仅命中设备名不会产生候选。

相关结果沿用同一套授权、目录、参数和分页预算。跨目标的同名操作仍给出完整获准的 `target` 枚举。搜索不代选目标，也不改变执行权限。

`search_tools({query?, toolset?, limit?, offset?})` 至少提供 `query` 或 `toolset`。普通查询默认每页 5 项，最多 20 项，[宿主工具分组模式](contracts.md#host-tools)另有限制。按返回的 `next_offset` 继续翻页。用 `search_tools({"query":"read_file"})` 查询时，OI 结果按操作名分组，返回 `name`、`description`、`parameters` 和 `direct`。多个目标从 `parameters.properties.target.enum` 选取。单个工作区可另有 `workspace` 供复核。[环境查询](#environment)用于辨认目标，搜索本身不会执行业务操作。Lua 只看见本次委托范围内的工具，`tools.parallel` 中每项都要独立指定所需的目标并通过复核。

在[目标架构](../architecture/oi-integration.md#code-mode)中，`code_exec` 保留模型原生入口。其绑定独立于工作区的 11 个标准成员，不能递归调用自身。执行器不可用时标明原因，保留可用的直接入口，不把仅限 Code Mode 的工具提升为 `direct`。另行获授的程序管理 Action 与其他实例操作一样按需搜索。发布后的程序同样适用来源去重和版本规则，比较执行范围时须包含程序身份、修订和依赖绑定。

## 一次调用怎样固定来源

- RA 保存请求对应的环境快照，按[摘要预算](#environment)展示本 Run 的工作区和 App 实例。Agent 按工具名和目标选择绑定。RA 创建 ToolCall，复核当前权限，将实例成员、业务参数、预期来源、执行范围和绑定修订交给所选 OIS。模型提供的路径、`session_id` 或工作区参数不能替代这份绑定。
- OIS 核验登记、授权和来源，OIC 将操作交给对应实例。同包多实例时，目录、调用的预期来源和回执中的实例 ID 必须一致。文件根、Shell 初始目录和项目 Skill 根服从同一有效目录绑定。进程可访问的真实边界由 Host 环境落实，Shell 起始目录本身不提供隔离。不能落实所需边界的成员不装配。RA 不在本机替代执行。`write_stdin` 只能续用原实例、工作区、目录绑定和执行身份的有效进程句柄。
- ToolCall 保留实际名称映射、来源、工作区、绑定修订及 OI `call_id`。连接失效、Host 离线、项目被删除或实例错配时报告原目标和原因。回执丢失时仅按 OI 声明的查询或幂等能力恢复，结果未知的普通操作不自动重放。

<a id="oi-events"></a>

## OIC SDK 双向接入

- **提交与收件。** 原生配对后，RA 内嵌 OIC SDK，复用本进程 Core 直连所选 OIS 的 Redis Streams。工具和工作区管理 Action 都用定向命令，回执沿原请求返回。[HTTP 适配器](../../../src/catalog/oi_http.rs)处理发现、配对和授权目录。对没有原生绑定的已配置 HTTP 连接，派发前选定 `POST /api/v1/exec`。同一请求不会因缺少回执换协议重发。
- **回到原 Run。** RA 在同一事务保存工具外发状态与待发命令。回执通过校验后，由本地运行事件推进原 ToolCall 对应的等待。前端仍通过 `GET /api/runs/{run_id}/stream` 读取该 Run 的输出。[完整时序](../architecture/oi-integration.md#outbound)
- **开放 Agent 入口。** RA 可另行授权，通过同一 SDK 登记自身能力，交由 OIS 发布。外部应用调用获准的 `call_agent` 后，RA 自行决定投递与会话。普通 OI 事实可以刷新目录或由订阅者处理，不自动进入对话。[收件与投递](../architecture/oi-integration.md#inbound)

<a id="session-skills"></a>

## Session 如何发现和读取 Skills

OI 官方 `skills` App 提供下列两个只读 Action。RA 通过原有 Toolset / Code Mode 工具发现机制暴露获授权的 Action 签名。装配新 Run 时无需扫描或注入 Skill 正文。列举产生的简介和读取产生的正文作为对应 ToolCall 的结果进入发起调用的 Run，之后按该 Session 既有的历史与压缩规则处理。每份 Skill 都是目录中的一项，无须为它单独注册模型工具。[OI Skills 契约](https://github.com/wyw-ai/loom-oi/blob/main/apps/skills/README.md) · [更新当前 Run 的 Skill 索引](agent-management.md#refresh-context)

| Action | 输入与结果 |
| --- | --- |
| `list_skills(product?, limit?, cursor?)` | 默认分页列举当前工作区和执行账户所有获授权根，返回名称、简介、`scope`、`product`、`root_id` 和 `ref`。可按产品过滤。列表保留不同根中的同名条目，不带正文。 |
| `read_skill(ref, resource?)` | 用列举得到的引用读取完整 `SKILL.md` 和包内可读材料的路径。需要某份材料时，使用同一引用另行指定相对 `resource`。每次读取由 OI 核对调用身份、来源、工作区绑定及目录授权。 |

默认的项目根是所选 Workspace 下的 `.agents/skills`（`product=shared`）和 `.codex/skills`（`product=codex`）。用户根位于同一 Host 上 OIC 为该 App 配置的 Home，缺省采用执行账户的主目录，也分别查这两个子目录。显式配置的根清单及调用者可读根由 OI 管理。用户根可以跨该账户的项目复用，项目根由本次调用命中的工作区实例确定。

列举返回的项目引用和游标须能核对原工作区与绑定修订，游标另绑定列举身份和筛选。RA 展示和保存引用时保留 OIS、项目和成员实例来源。即使一个 Run 同时选择 A 和 B，也不能在 B 用 A 的引用读取同名项目包或续读 A 的下一页。范围不符时应在目标工作区重新列举。

## 默认随装本机 OIC

OI 可独立运行。RA 发行层可通过脚本手动部署，也可用 Docker Compose 自动部署，组合启动或复用已有 OIS。单机标准安装随附独立 OIC，内嵌 SDK 仅负责 RA 协议接入。管理员可在向导中将本机 OIC 与选定 OIS 配对，组合部署可在预授权范围内自动配对。Host 登记与发布、RA 消费分别授权。容器环境显示实际挂载范围。

本机和远端使用相同的本地静态工作区 Bundle。OIC 的通用安装库只按清单安装 `workspace`、`filesystem`、`shell`、`skills` 四个包，首次初始化唯一的 `workspace-manager` 实例。Workspace OIApp 创建默认项目，请求 OIC 为项目启动其余三个实例，并为项目绑定真实成员，管理与执行分别授权。RA 从已配对的 OIS 自动发现获授权的发布。已有工作区管理入口且没有项目的 Host 仍可管理。

多 Pod 部署共享 RA 的连接、授权和选择，按同一规则刷新目录。每台目标 Host 独立安装一次，不随 Pod 创建本机工作区。重复启动、同步或扩容均不重建项目，也不重开已停用或删除的默认项目。

<a id="service-baseline"></a>

## 上线版核对与一次性切换

**现状。** RA `00396ab` 与 OI `dab0f01` 仍使用 Service。下面的字段只说明现有部署的行为。

| 核对项 | 当前部署 |
| --- | --- |
| 来源 | `GET /api/v1/consumer/services` 提供获授成员，按 OIS 实例和 `service_id` 区分，可包含多台 Host 的成员。账号和凭据的权限分别核验。 |
| 发布 | 安装计划可含 `publish: true`，包清单可声明 `service.name`、`service.actions`。OIC 代申请托管发布，工作区管理入口和各项目执行入口分别发布。 |
| 插件 | [现行目录](../../../src/catalog/oi_workspace.rs)将工作区管理与执行分开。项目按 OIS 实例与 `workspace_id` 汇合，执行入口不在普通 Service 中重复列出。普通 Service 按一项一个 Toolset 加载。 |
| 选择 | 用户可分别多选工作区与普通 Service，已有会话按[管理 API](agent-management.md#service-baseline)显式更新。 |
| 模型 | [现行环境目录](../../../src/engine/discovery.rs)按 `target` 聚合，`kind` 为 `workspace` 或 `service`。项目使用 `workspace_aliases`，普通入口使用 `service_aliases`。 |

**目标切换。** 导出原选择、授权、主体、真实成员来源和修订，分别核对每个 Agent 的允许范围、默认项及每个 Session 的实际选择。逐项映射到同一实例或同一项目内的同一执行范围。旧集合只覆盖部分操作时写入固定成员集，不升级为整实例权限。保留显式空集。不能证明等价的项标记待确认并禁用，不按名称、路径或顺序配对。

切换前排空或终止受影响的委托与调用，核对新旧有效范围，无意外新增成员后启用。历史调用和回执保留原始标识用于追溯，不再用旧标识派发。移除 Service 同步、双集合选择和别名回退，不双读双写，不按旧配置授予新权限。

<a id="legacy-selection"></a>

## 早期单选版本的历史记录

以下是历史资料，不能用于本分支的新部署或脚本。

下文仅供核对早期单选到多选时的历史行为。迁往实例目录以[一次性切换](#service-baseline)为准。[Run 的选择与来源快照](../../../src/catalog/run_selection.rs)

### 旧部署的自动发现

当前连接按 `auto_workspaces` 和 `workspace_owner` 更新账号候选，新建连接默认每 5 秒同步。旧记录可能出现按 Host 聚合的 Service、`workspace_ref` 和 `{host}_{action}`，不可据此推断新版工作区、管理权或服务归属。

[现行本机安装方式](../../../deploy/local-workspace/README.md)以 `LOOM_OI_LOCAL_URL`、`LOOM_OI_LOCAL_INSTANCE_ID`、`LOOM_OI_LOCAL_WORKSPACE_TOKEN` 连接回环 OIS，多管理员环境使用 `LOOM_OI_LOCAL_OWNER` 确定账号。令牌保留在服务端。

既有部署可能使用 `LOOM_WORKSPACE_SERVICE` 和 `session_id` 参数。它们仅供盘点存量。迁入[统一目录策略](#directory-binding)前，由管理员核对原项目、主体、实际资料与授权，显式迁移并验证后撤下旧入口。无法确认的对应关系保留待核对，不凭目录名、会话号或旧权限自动认领，也不在新绑定失败时回退到旧调用。

### 旧版手工配置与单选 API

旧部署曾在官方 `internal-tools` 实例设置中手工登记。新部署不填写该配置。以下仅用于辨认旧版 `PATCH /api/settings/office` 的增量示例，每个项目在 OI 上已有独立的文件根、Shell 实例和 Skills 项目根。

```json
{
  "service_aliases": {"docs-search": "docs"},
  "workspaces": [
    {"workspace_ref": "loom-one", "service": "one-project", "host": "mac", "channel": "mac-channel"},
    {"workspace_ref": "loom-oi", "service": "oi-project", "host": "mac", "channel": "mac-channel"}
  ]
}
```

默认匹配 11 个同名发布成员。发布者用了别名时，可以在工作区条目里写 `"members":{"view_image":"preview","read_file":"read_file"}`，显式列出本项目要提供的映射。RA 核对选定的 Service、Channel、底层 Action 和 Agent 授权，并在派发时核对固定来源。两个项目复用同一固定执行来源会报告冲突。实际文件根、Shell 的执行权限和项目内 Skills 解析由 OI 配置决定。

1. Agent 配置绑定相应 Toolset 或单项并授予权限，可设置 `default_workspace: {"instance":"office","workspace_ref":"loom-one"}`。
2. `GET /api/agents/{id}/workspaces` 列出该 Agent 可用的选择。`POST /api/sessions` 的 `workspace` 及 `PATCH /api/sessions/{id}` 的同名字段接受这两个标识。显式传 `null` 清除工作区。旧版 WebUI 在对话侧栏切换项目，输入框的工具提示通过 `GET /api/agents/{id}/tools?instance=office&workspace_ref=loom-one` 取得所选项目的实际工具名。新版 WebUI 在聊天输入框下方更改本会话的工作区与服务。
3. 旧版受理 Run 时固定 Session 的选择。模型请求和上下文预览都带一行受信的 Host 和项目提示。首次常规推理固定本次 Run 的 OI 工具目录，后续推理和重启恢复沿用该映射，搜索和派发继续核对实时授权。其他来源沿用各自的装配规则，例如获授权的 Agent 在 Run 中新安装并获授的 Lua 工具可在下一轮使用。切换 Workspace 从下一次 Run 生效。ToolCall 保存实际使用的成员、来源和回执。

### 当时的升级行为

- 旧单选迁移为单元素集合，显式清空保持空集，未设置的默认值沿用原语义。保留原 Agent 的 Service 范围和既有 Session 实际可用的选择，不能借升级自动扩权。新旧视图并存时，插件须依据管理 App 提供的明确映射与 OIS 核验的实际来源确认新旧身份，才能合并。
- 既有项目和服务别名用于区分目标。同一 Host 上的多个实例需能用别名区分。不同 Host 可各有同名项目。无法确定映射时显示待确认，不按名称、路径或列表顺序猜测。手工发布的普通 Service 保留原用途。原有直连 MCP 需在 OI 侧发布，再依真实来源重新核验授权。
- 在途 Run、已保存的 ModelCall、ToolCall 和 OI 回执保留原来源与名称，旧绑定失效时不能重放到新实例。历史项目 Skill 引用若只包含 `root_id/包名` 且无法验证项目归属，要求从目标项目重新列举。

## 验收

[双 Host 端到端测试](../../../tests/environment_targets_e2e.py)以两个隔离 OIC、同名 `loom` 项目和两个真实 Browser 实例验收。参考脚本头部准备本分支重新构建的 Worker。加 `--ui` 在[网页选择器](../../../tests/capability_picker_live.cjs)中按应用和按设备分别设置允许范围、整项和单项默认值，再新建、编辑会话。加 `--live` 运行真实模型。双向交换读文件设备与浏览设备，核对真实派发来源、随机文件编号、独立网页请求和标题。两项目都可用且用户没有指定设备时，必须先澄清。缺失目标、错误目标、撤权、越权和空选择另经确定性断言检验。

[实例与项目选择](../goals/oi-http-workspaces.md#app-selection) · [双 Host 同名工作区与 Browser](../goals/oi-http-workspaces.md#environment-targets) · [Windows 安装 Browser 与同一 Run 验证](../goals/oi-http-workspaces.md#windows-bundle) · [MAC-WS-01 与跨仓补充检查](../goals/oi-http-workspaces.md#mac-ws-01)覆盖真实 macOS Host 的双项目交错读写、同名 Skill、单会话多选、同源去重、授权变更和恢复。验收分别记录目录快照、对模型实际暴露的工具、ToolCall、OI 调用号、实例与实际目录。历史单选用例保留为回归基线。
