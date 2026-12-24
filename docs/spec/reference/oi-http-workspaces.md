# 接入 OIS、管理工作区与装配会话工具

对 `per_subject` 目录，Workspace 插件将用户和 Agent 映射到通用的 `actor1.<owner>.<actor>`，双方使用同一版本的身份契约。RA 从已绑定的 Run 取得用户、Agent 和会话，生成 Core 的 `invocation.caller` 与并列的 `session_id`。会话作用域与 Agent 身份分开。模型输入、Code Mode 子调用均不能指定调用者。提交重试仍逐项比较原始命令。跨版本要排空受影响的请求、同时更新 RA 和 OIS，再恢复工作区流量。签发域和编码见 [OI 目录身份契约](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/reference/workspace-directories.md)。该约定适用于工作区，管理 SDK 和其他应用的调用身份需分开核验。

新连接通过 HTTP 发现、配对并同步授权目录。原生绑定完成后，管理和执行请求通过[内嵌 OIC SDK 与 Core](#oi-events)送往 OIS。`transport: oi-http` 是目录适配器配置，不能据此推断实际调用走 HTTP。[工作区与 Service 多选](#selection) · [远程装包](#package-manager) · [显式刷新](#refresh-tools) · [升级核对](#legacy-selection) · [目标与验收](../goals/oi-http-workspaces.md)

<a id="device-join"></a>
## 管理员添加设备

1. 官方插件启用且连接已绑定时，管理员对 `POST /api/agents/{id}/device-invitations` 提交空对象。目标 Agent 必须归当前所有者且允许自动接入。仅使用部署方指定的 OIS 和下载地址，不信任浏览器传入的目标地址。
2. 返回 `host_id`、`instance_id`、`expires_at` 和一条 Windows PowerShell 命令。邀请仅用于此次设备接入，禁止记录到聊天、日志和长期配置。安装包按签发时指定的 SHA-256 校验。设备通过 HTTPS/WSS 对接 OIS，回环开发允许 HTTP。
3. 设备在本地确认范围后，OIS 发布获授的执行服务，后台发现任务更新已有授权目录。按所有者和 Agent 的稳定标识核对受托对象，再取工作区策略与当前 Session 的交集。没有管理授权时仍能选用执行服务。
4. `GET /api/agents/{id}/device-invitations/{host_id}` 读取该 Agent 的工作区目录。仅当匹配绑定的 OIS 和 Host 且可装配时才返回 `ready` 与 `workspace`。等待和错误状态不能作为授权成功。签发与查询均不创建会话或调用模型。

[部署条件和手工验收](../../../deploy/README.md) · [Windows 隔离验收](../../../tests/device_join_windows.py) · [网页操作断言](../../../tests/device_join_windows.cjs)

<a id="device-apps"></a>
## 发现应用和我的设备

管理员通过左下角齿轮进入 **Loom OI** 分组。两个页面沿用设备邀请的官方 OIS 连接、所有者、Agent 和自动接入策略。这里仅显示该 Agent 经受托邀请接入的设备。一个普通工作区的可见性不代表其 Host 同意管理。整个流程无需创建 Session 或让模型调用工具。

1. **我的设备**（`/webui/#view=devices`）选择 Agent 和目标设备。新设备在 Registry 接入命令中可选应用管理。现有 Windows 设备可复制网页命令，在设备上核对 OIS 和设备身份，确认发布者、需要委托的本地包完整列表（如 `bundle:workspace,code-mode`）及可选只读目录。命令下载并核验站点发布的 Windows 安装包，重启 OIC。重新检查后生效。未授权、已离线、没有已登记设备分别提示下一步。
2. **发现应用**（`/webui/#view=discover`）从所选设备的自动 Registry 分页读取可见版本，按设备平台、架构和发布状态筛选。不同类型或发布者的同名包各自展示。未经本机允许的发布者只能浏览。选定版本后预览下载摘要、应用、操作和实例。单包可只安装。选择「安装后启动实例」时默认一并发布 Service 并授权给页面上选定的 Agent，可取消授权以仅在设备运行。预览须显示 Service 名和实际授权的 Action 列表。变更任一选择会使旧预览失效。工作区 Bundle 须填写本机已批准的准确目录，只授权文件读取。
3. **我的设备**核对安装版本、实例就绪与登记状态。升级在确认前列出要暂停和重启的实例。先停止、移除引用实例再卸载，涉及管理实例时逐个列出会一并移除的子实例，确认的修订不匹配则重新核对。移除保留工作区文件，卸载 Bundle 后列出保留的成员包。实例的就绪、发布和 Agent 可用状态分别显示。升级沿用原有范围，新增操作不自动获得授权。
4. 修改或撤销委托在设备上完成，见 [OIC 本机命令](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/reference/cli.md#app-management)。本机未同意的权限扩大、其他来源的包或其他所有者的实例不能通过该网页操作。

`GET /api/agents/{id}/device-apps` 读取设备清单。操作使用 `POST /api/agents/{id}/device-apps/{channel}/{action}`，正文为操作参数。只接受查询、安装计划与提交、升级、卸载、启动、停止、移除这组操作。RA 依据认证身份生成受托对象并核对 OIS 实例。网页不能提交 OIS 地址、连接、凭据或受托对象。RA 只投影展示所需的返回字段。安装及升级预览均指定版本和 SHA-256，安装按原计划提交。切换设备会丢弃旧响应，不自动重放变更请求。

单包启动预览可随实例传入 `publish: true`。只原样提交 OIS 返回的不透明 `plan_id`。网页管理 API 仅允许管理员调用。Agent 使用下述受限安装工具。RA 仅对本站官方 OIS 的认证目录识别 `metadata.device_app`，核对邀请受托对象、Host、通道、应用实例、发布者、包名、操作与修订。使用已有 OI Service 的选择和调用前复核，不写永久 Toolset 通配授权，不把设备应用当成工作区。即使另一 Agent 获得同名工具或工具集授权也不能越过邀请边界。

变更后立即刷新这个连接的共享目录，等待登记和发布传播。返回 `refresh` 为 `ready` 表示已在所选 Agent 的可用 Service 中核对实例，`synced` 表示目录已同步，`pending` 表示设备操作已提交但尚未核实目录，后续沿用周期同步。列表中的 `agent_available` 只反映当前 Agent 可选范围。新会话按默认 Service 策略装配，显式限定的会话不自动扩权。已运行的回合保留快照，旧授权撤销后拒绝调用。

升级已有站点时先更新 OIS 及带 Registry 接入清单的 Windows 客户端分发包，更新 RA 配置的下载摘要。新增资源改变了官方 WebUI 清单，按[发布与就绪检查](../goals/webui.md#webui-release)显式切换插件到 `1.16.0`，保留原启用状态与访问范围。

[Windows 联验脚本](../../../tests/device_apps_windows.py)使用临时目录、回环 HTTPS/WSS、本机 RA、OIS、Registry 和独立 OIC 配置。传入 `--bin`（含三个可执行文件）、`--registry`（Registry 的 app.yaml）、`--publisher`、两个 `--catalog`（含 manifest.json 和对应发行包）、`--browser`。需要 Node、Playwright 和 Chromium。另用 `node tests/device_apps_browser.cjs` 验证切换、过期响应和非管理员视图。

<a id="connection"></a>

## 首次接入与多个 OIS

1. 单机管理员登录后，RA 后台检查已知回环地址、默认端口 25100、示例端口 25220 和宿主指定的 `LOOM_OI_LOCAL_URL`。打开「OI 连接」也可手动重查。通过 `/.well-known/loom-oi` 的协议和稳定实例 ID 识别新版 OIS，页面仅向管理员提供连接操作。组合部署使用初始化时配置的 OIS 地址，不以各 Pod 的回环地址识别 Host。
2. 「连接 Loom OI」只提交 OIS 的 URL。RA 按 OIS 的稳定 `instance_id` 复用连接，从 `GET /api/v1/consumer/services` 读取获准消费的 Service 和成员签名。公开服务可直接连接。需要受保护的 Service 或成员时，管理员在 OIS 的授权页确认验证码及范围。先连接公开部分后也可通过「管理服务授权」补授权。RA 后台兑换并保管消费凭据。RA 登录令牌和 OIS 管理令牌分别留在各自站点。
3. 同一 Agent 可关联多个 OIS。设为默认仅影响向导预选。普通 Service 可横跨 Host，按「OIS → Host → Service」选择时，只纳入选中 Host 的获授成员。可显式选多台 Host。目录刷新时按原范围重新取交集。

管理 API 为 `GET /api/oi/local`、`POST /api/oi/connect`（`{url}`，主动授权可附 `authorize:true`）和 `POST /api/oi/pairings/{pairing_id}/complete`。每次调用都固定 OIS 实例和 Action 来源。远端配对须使用 HTTPS，本机可用回环 HTTP。已配旧版实例继续使用原有凭据与 Service 授权。

<a id="catalog"></a>

## 一份目录如何供两个插件使用

官方 `internal-tools` 插件按连接同步授权目录，负责鉴权、来源映射和调用适配。官方 `workspace` 插件消费同一份目录，负责工作区视图、管理操作和会话装配。它只向已发现的管理入口查询项目详情，不另扫 Host、不直连设备上的独立 OIC、不在 RA 创建托管 Service。即使没有 RA 在线，OI 也能恢复实例和发布。

| 授权目录中的用途 | RA 处理方式 |
| --- | --- |
| `loom.oic.v1` | OIC 自带的 Host 管理入口。安装和发布权限单独核对，不能由工作区使用权推导。 |
| `loom.workspace.manager.v1` | 一台受支持的 Host 有一个工作区管理 Service。允许在没有任何执行 Service 时发现 Host、列出空清单并创建首个工作区。管理成员不随工作区执行授权进入 Agent。 |
| `loom.workspace.v1` | 每个工作区一份聚合执行 Service。按稳定工作区身份与管理记录相联。它进入工作区选择器，不在普通 Service 中再提供一次。仅有执行权时也可以从授权目录选择，管理操作不可用。 |
| 普通 Service | 无工作区用途声明的普通发布按一个 Service 一个 Toolset 登记。自动同步目录，默认由用户显式选用。 |

两项工作区声明是 Workspace OIApp 与 RA 插件之间的版本化契约，彼此互斥。OIS 按通用授权核验登记、发布者、成员来源与绑定修订，在目录中传递 `metadata.capabilities` 字符串数组，不推断工作区用途或组装项目。RA 插件核对可信发布者、声明、实际成员签名及来源后解释工作区身份与归属。仅有自报标签、名称前缀、App Code 或文件与终端的组合都不足以认定工作区。已知托管项声明丢失、冲突、版本不支持，或专用插件关闭时，保留可诊断的状态并禁用对应入口，不作为普通 Service 重新导入。[目录实现](../../../src/catalog/oi_workspace.rs)还可识别先前的固定项目配置，见[升级核对](#legacy-selection)。

- **目录身份。** 以 `(instance_id, service_id)` 识别 Service，以 `(instance_id, workspace_id)` 合并管理与执行视图。地址、显示名、别名、项目路径和列表顺序不参与身份判断。不同地址指向同一 OIS 时复用记录，各账号和凭据保持自己的授权视图，不能把它们的权限相加。另一 OIS 的同名资源独立存在。
- **刷新。** 首次连接、新 Host 登记、权限或发布变更、周期同步和手动刷新使用同一套更新规则。完整读取所有分页后按修订替换该来源的视图，迟到的旧结果不能覆盖新状态。拉取失败保留最后成功时间和有权查看的旧记录并标为过期。明确撤权优先于缓存，无法验证绑定或当前授权时禁止派发。
- **设置。** 新连接在授权范围内默认打开「自动同步 Service 目录」「启用工作区管理」「自动接入新发现的工作区」。关闭自动同步后仍可手动刷新。关闭管理只收起管理操作，不注销项目或撤销独立的执行授权。关闭自动接入后新项目等待显式接入，已选项目仍按原授权核对。三项设置均不代替 OIS 授权，也不会把新条目自动勾入已有 Session。

<a id="management"></a>

## 工作区管理

「设备与工作区」与「Agent」「OI 连接」同级。连接页负责连接和授权，工作区页按 OIS 和 Host 汇总获准查看的项目。页面显示名称、稳定别名、环境、所选 App、实例状态、可用成员、执行 Service 和故障原因，并以 RA 持有的选择列出当前账号有权查看的关联 Session。管理数据来自 OI，RA 只保存连接配置、选择、别名和可刷新的视图。

| 管理意图 | 通过管理 Service 调用的 Action | RA 处理 |
| --- | --- | --- |
| 浏览与诊断 | `list_workspaces(cursor, limit)`、`get_workspace(workspace_id)` | 分页合并项目状态，区分期望状态、实际实例和执行发布。 |
| 选择环境和 App | `list_available_apps(environment)` | 展示当前环境可用的已装包和配置项。缺包可由 Host 管理员本机安装，或经获准的 [Host 管理 Service](#package-manager) 补齐，完成后刷新候选。 |
| 创建或修改 | `create_workspace(name, environment, apps)`、`update_workspace(workspace_id, revision, changes)` | 提交定义或增减 App。过期修订须刷新后确认。按请求身份查回进度，避免超时后重复创建。 |
| 启停、恢复或删除 | `start_workspace(workspace_id)`、`stop_workspace(workspace_id)`、`delete_workspace(workspace_id)` | 失败时显示具体实例和重试入口。停止后可用原 ID 恢复。删除前展示关联 Session，删除不删项目文件或共享包。 |

管理操作通过管理 Service 交给 Host 上的官方 `workspace` OIApp。[管理调用](../../../src/catalog/workspace_manager.rs)与工具调用共用[来源和传输选择](#oi-events)，回执按管理请求归位。管理 App 保存项目定义和期望状态，按项目请求 OIC 配置、启动和登记独立实例。由管理 App 申请管理发布，并为各项目选取实际可用的实例成员申请聚合执行发布。OIS 核验登记、成员绑定和发布权限。改名、启停和增减 App 沿用原工作区 ID，删除后同名重建取得新 ID。RA 不持有可独立改写的第二份定义。

管理页可见准备中、部分可用、已停止、离线和失败的项目。新 Session 只能选具有获授权可用成员的工作区。部分可用时仅装配有效成员，标出其余成员的状态。已有 Session 保留失效选择和原因，其他项目及历史仍可访问。即使全部工作区离线，也能继续纯对话。关闭页面、取消选择或停用 RA 插件不停止 Host 实例。

<a id="package-manager"></a>

## 通过 Host 管理 Service 安装并使用 App

独立 OIC 由宿主和内置 `oic` 管理 App 组成。Host 与 OIS 配对时一次确认可远程管理的范围。OIC 登记并代为申请，OIS 依据实际登记和授权自动发布该 Host 的私有管理 Service。仅批准设备上线时不开放远程管理，可事后补授。它与 Workspace OIApp 的工作区管理 Service 分开授权。RA 按普通 Service 消费，只有已获准且在该 Session 启用的成员可供 Agent 使用。RA 不下载包或执行安装。

**首次接入时的选择。** 设备配对批准的管理调用方可以是 RA 的受限消费身份。RA 另按本地授权，核对 OIS、Host 身份和宿主内置成员。配置设备接入时，有权者可同时指定管理 Agent、获准的管理成员及适用会话，或沿用已有的匹配策略。RA 在发布可见后按这份决定落实允许范围与选择。它只影响明确指定的对象，不能因为普通 Service 与设备同名就自动选中。若仅授予 RA 连接权限，Agent 仍不可管理；若只批准 Agent 可用但未选择会话，应提示在目标会话启用，刷新不能补此项。

| 步骤 | 调用与判据 |
| --- | --- |
| 定位 | Agent 用 `search_tools` 找到已选 Host 的管理成员，通过 `code_exec` 调用 `get_host`、`list_apps`、`list_instances`，核对主机、包和已有实例。目标由绑定确定。 |
| 预览 | 对可信 HTTPS 发布地址直接调用 `plan_install`。无需 Registry。需要按名称检索时，才按授权使用 `add_registry`、`search_packages`。 |
| 确认 | 计划列明目标 Host、来源、平台、版本、产物摘要、实例、待发布成员及拟授权的调用身份。RA 同时展示受影响的 Agent、Session 和工具别名。已有授权覆盖时直接执行。否则由有权者一次确认本次所需变更，各方仍独立核验。缺少授权时报告未满足的条件。 |
| 安装与启动 | 调用 `install_app(plan_id)`。安装并使用的计划已包含创建或复用实例、启动与申请发布，逐项核对结果即可。只装包时不启动，后续可按需调用 `create_instance`、`start_instance`。计划、产物或授权范围改变时重新核对，旧批准不能用于不同内容。结果不明时按原请求查进度，重试复用已完成步骤。 |
| 发布 | 清单可用 `service.name` 和 `service.actions` 声明拟发布的成员。OIC 代为申请，OIS 核验已登记的真实实例、成员和发布权限后托管 Service。清单本身不授予权限。普通发布及动态登记路径继续可用。 |
| 在当前会话使用 | 针对“安装并使用”的明确请求，按预授权或本次确认，OIS 授予相应消费范围，RA 将获准成员加入该 Agent 的允许范围，仅自动选入发起 Session。不得改变默认选择或其他 Session。单纯安装、发布或发现不会自动选中。随后由 Agent 调用 [`refresh_context({"scopes":["tools"]})`](#refresh-tools)。 |

安装和实例契约由 `loom-oi/docs/spec/reference/packages.md` 维护。[Windows 安装 Browser 验收](../goals/oi-http-workspaces.md#windows-bundle)

<a id="selection"></a>

## 从 Agent 默认值到一次 Run

工作区和普通 Service 是两份独立的集合，均允许选择零到多项。同一台 Host 的两个项目可以同时选，也可以跨 Host、跨 OIS 组合。每个工具名明确指向自己的执行位置，无须指定主工作区，排序不决定落点。

| 时机 | 工作区 | 普通 Service |
| --- | --- | --- |
| 配置 Agent 可用范围 | 默认可选当前账号已接入且获授权的全部工作区，含以后符合条件的新项目。可改为仅指定项或禁用。 | 显式选择允许使用的 Service，可进一步限制 Host 和成员。新发现的普通 Service 默认未勾选。 |
| 配置 Agent 默认值 | 从允许范围选零到多个工作区。 | 从允许范围选零到多个 Service。 |
| 创建 Session | 未指定时复制当时的默认集合。显式空集表示本会话没有工作区。 | 独立处理，未指定时复制当时默认集合。显式空集表示本会话不用普通 Service。 |
| 修改 Session | 可新增、移除、全部清空，未提交的集合保持原值。 | 同样可独立调整，不能借此越过 Agent 或连接授权。 |
| 受理 Run | 固定选择、实际获授成员、实例、工作区、执行范围和绑定修订。 | 在同一份快照中固定选中的 Service、Host 限制、发布成员及来源。 |

1. **选择校验。** 默认集合必须属于允许范围。新建或新增选择时重验可用性。默认项已失效时，提示具体对象并允许移除或重选，不自动替换。拒绝越权、失效或有歧义的新增项，保留原配置。Agent 默认值变更只影响以后创建的 Session。已有 Session 的选择不因默认变动、默认 OIS 变化或新项目出现而改变。
2. **管理权单列。** WebUI 的操作者使用其管理授权。Agent 的工作区管理能力默认关闭。只有显式授予对应管理入口、且该 Session 启用后，获准管理的 Action 才能由 Agent 通过搜索与 Code Mode 调用。选择项目、获得 Shell 或勾选同一 Host 的普通 Service 都不授予管理权。
3. **变化何时生效。** 改选、增授和新增已就绪 App 默认从下一 Run 装配。要在原 Run 使用新成员，须[显式刷新](#refresh-tools)。整集合授权覆盖其范围内后续获准的新成员，单项授权不能自行扩张。只有当前仍有效的成员可供搜索与派发。缩减权限、停用、移除或来源修订不再匹配时，后续受影响的调用立即被拒绝，已经执行的调用仍归原记录。
4. **空选与省略。** 例如 Agent 默认工作区为 A、B，默认普通 Service 为 X、Y。创建时只传空工作区集合，结果为无工作区且保留 X、Y。随后只把 Service 改成 Y，工作区仍为空。显式空集不会被回填，原 Session 也不跟随以后的默认值。

<a id="environment"></a>

## 当前环境中可核对的入口

1. Run 沿用选定的 OI 工具目录，按工作区汇总 `host`、`workspace_ref` 和 `alias`。托管发布提供有效信息时再列 `binding_revision` 和共享范围 `scope`（`shared`、`session`、`agent` 或 `user`）。绑定修订只用于辨认入口，无法证明其中的文件没有更新。手工配置不得用连接修订冒充项目修订。
2. 初始 `Current workspace` 只描述快照与隔离范围。完整摘要的 `discover` 只列实际提供的 `directory_info`、`list_directory`、`find_files`、`list_skills` 对应的模型工具名和调用方式（`direct` 或 `code_exec`）。按底层 Action 识别，缺项省略。超出[默认提示预算](agent-management.md#self)时，全部工作区一起精简到 Host、别名、引用。仍超限时只给总数。保留实际工具签名和授权，不截断 JSON，不自动探查，不注入文件清单、正文、主机路径、连接配置或用户标识。分支私下推演沿用自己的只读边界。
3. 已知签名可直接使用。缺少任务所需的操作或签名时，`search_tools` 可按 Host、工作区引用、别名或关键词 `workspace` 查询。结果中工作区成员附带 `workspace` 供复核，保留精确工具名优先，同等匹配时优先展示发现操作。只返回 Run 目录与当前选择、授权和绑定仍一致的成员。[刷新](#refresh-tools)用工具回执说明变化，初始提示保持不变。搜索命中、实际列目录、读取正文分别有不同的证据效力。

One 可以从经历、当前认知和 Matter 提出待确认的问题。RA 不给具体经历预设查询或动作。若有几个项目都可能相关，需要再核对当前证据。未选、操作受限或找不到材料时保留未知，回忆中的来源不能替代本次权限与读取。

<a id="directory-binding"></a>

## 项目目录与身份绑定（目标，待实现与联验）

工作区管理页按官方 `workspace` App 的声明展示共享或按主体分配的策略、当前可用成员和可选 WebDAV 状态。默认共享，按主体分配时可以选择 Session、Agent 或用户。管理员修改策略须预览受影响的绑定和资料，旧审批与在途操作不能改指新目录。OIC 上的工作区维护实际目录，RA 只保存选择、调用依据和回执。新建一份目录不增加项目、Service 或 Toolset。

**Agent 如何工作。** 在工具说明和预览里用“项目共享”“本会话专用”“该 Agent 共用”或“该用户共用”提示文件可见范围，并列出可用别名。举例说，`dev_read_file` 读共享代码，`office_write_file` 用相对路径 `report.md` 保存本会话的结果。模型无需先调用分配工具、选择物理路径或填写身份。浏览候选、刷新、搜索工具或检查目录状态都不建目录。实际需要目录的获准操作由 OI 按策略解析或分配，成功回执给出项目别名、相对路径与实际结果。缺少权限、主体不可核实或已归档时说明原因和允许的下一步，不写到其他项目、共享根或 RA 本机。

**可信主体与范围。** 各工作区独立核对本次目标。RA 从受信的所有者、Agent 和 Session 记录取得策略要求的主体证明，绑定本次调用与目标，交由 OI 核验。区分颁发方、租户、主体类型与稳定标识，换副本保持不变。按 Session 分配时，[实际调用者](../architecture/oi-integration.md#actor-identity)仍是 Agent。模型参数、浏览器会话号、会话标题和来源消息作者均不能充当证明。直接工具和 Code Mode 子调用执行相同校验。

**重试与恢复。** RA 在调用记录中保留原 OIS、工作区、主体范围、返回的 `binding_id` 和相关修订。不同目录的同名工具不能合并。首次分配回执丢失时按原请求查证，不能重放结果未知的文件写入。绑定引用本身不授予访问权。

**查看、归档和交付。** 项目执行 Service 的可选成员沿用[扩展工具的按需发现](#tool-exposure)，不增加默认 11 个标准工具。用 `directory_info` 查看当前目录。关闭会话、移除选择与清理 Run 都不触发归档。只有获准的 `archive_directory` 能在预览影响范围并明确确认后归档，保留内容，回执不明先查原操作。归档后写入不能隐式复活目录，需要继续时显式使用获准的 `start_directory` 开启空目录。旧句柄和批准不能继承到新绑定。WebDAV 可选，仅向获授权者提供当前绑定的访问入口。未配置时仍能用文件工具完成任务，访问入口异常时分别报告文件结果与链接状态，禁止返回凭据或把链接当作授权。

### 在已有会话委托安装设备应用

「我的设备」中的管理员授权只影响当前 Agent。通过带预期修订的 Agent PATCH 保存 `grants.device_apps`，键为已接入的设备通道 ID，值为 `{"publisher":"lab","packages":["viewer"]}`。删除键撤销该设备的安装委托。未配置时隐藏工具，也不能通过自行修改工具、获取工作区或连接 OIS 获得此权限。设备本地许可和现有 Agent 授权仍是独立的上限。更换发布者、其他设备、新的管理操作都不能继承已有权限。

- `device_apps` 是按上述委托装配的直接工具。参数为 `action`（`search` 或 `install`）、可选的 `host`、`app` 与 `version`。只授权一台设备时可以省略目标。若有多个委托，即使其中仅一台在线也需要准确指定。仅在调用时按实际受托身份查设备与 Registry，不在启动时扫描设备。只支持本机允许的单个 Registry 应用，不接受任意下载地址、凭据、配置、实例来源、Bundle、升级或卸载。
- 查找过滤已弃用和未委托的发布者。安装单独发起，核对精确包名、版本及摘要。未指定版本时选数值最大的稳定三段版本，冲突时停止。设备计划固定默认实例及发布操作。在同一 ToolCall 保存原计划和授权范围，不接受模型提供的计划或授权数据。包名逐项匹配，空清单表示每次审批。清单外同一发布者的安装使用原 Run 的管理员审批和接续机制。提交前复查 Agent 修订、有效委托与设备归属。恢复只沿用原计划。
- OIC 实际安装和发布后，通过新鲜的 OIS 目录复核设备、实例、发布者、包、完整操作集合及修订。只在这次授权下加入发起 Session，复用工具刷新，在同一事务中保存 Session 的新增选择、该 Run 的绑定、修订与回执。若 Agent 或选择并发变化则不提交。设备端成功、目录未就绪或本地事务失败时分开报告，不因未选中而另做一次安装。
- 从同一个 Run 的下一次推理开始，新增工具可按返回的名称通过 `search_tools` 和 Code Mode 使用。既有的模型请求、其他 Session 的选择和默认 Service 不变。普通 `refresh_context` 的权限不变。管理员撤销安装委托只关闭后续的安装入口，已发布应用仍按设备实例的授权和停用流程管理。

[Windows 隔离联测](../../../tests/device_apps_windows.py) 加 `--agent` 后使用脚本化模型、真实 Registry、RA、OIS 和独立 OIC。验证免确认与审批、旧会话隔离和原 Run 刷新。真实模型另按[已有 Session 验收](../goals/oi-http-workspaces.md#windows-bundle)核对同一 Run 的实际页面回执。

<a id="refresh-tools"></a>

## 在当前 Run 刷新工具

[`self.update`](agent-management.md#fields) 修改默认选择时，已有 Session 的选择保持原值。`remote-agent` 的 `refresh_catalog` 只更新 RA 候选目录。项目工作区不包含 RA 配置，`ra-home` 作为独立的[文件维护入口](home.md#ra-home)按需使用。

[`refresh_context`](agent-management.md#refresh-context) 的 `tools` 范围只更新当前 Run 的可用工具目录，不申请授权、不替用户选择 Service 或工作区，也不提交 HOME 配置。后台自动同步只更新候选目录。

1. **核对范围。** 重新读取已配对 OIS 的有效发布，将当前消费授权、Agent 允许范围、Session 已选项与可用成员取交集。仅有安装权、未获使用权或未选用均不能激活。按下文的来源规则去重，有冲突时报告并保留原名，不把同名成员改指其他实例。
2. **在模型调用之间切换。** RA 按原调用标识在同一事务保存新目录修订和刷新回执，返回修订及新增、失效和受阻项。重复请求复用原回执，迟到的刷新不得覆盖较新的结果。下一次 ModelCall 起使用新修订，无需开启新 Run。没有变化时复用原修订。读取不全或刷新失败时保留原目录，已知撤权立即生效，无法核实当前权限时拒绝派发。
3. **保持模型输入稳定。** 新成员先通过 `search_tools` 按需发现，经 `code_exec` 调用。刷新差异作为工具回执追加，不改写历史、系统提示或本 Run 的原生 `tools[]`。保留原有 `direct` 名称、签名与顺序，下个 Run 再按常规规则生成原生列表。执行器缺失时标明阻塞原因，不能在 RA 本机代跑或临时提升为 `direct`。
4. **保留原请求。** 与刷新同一模型响应发出的其他调用、已登记的审批、在途脚本及其子调用、重试和迟到回执都沿用各自的原目录与绑定。换 Pod 也按已保存修订接续。刷新不扩展旧委托或复用旧批准。每次新派发仍复核当前授权、选择和来源，失效则拒绝。

<a id="tool-exposure"></a>

## 工具命名、发现与去重

先按选择和授权确定实际可用成员，再判断同源，最后生成该修订的名称映射。WebUI 预览、模型直接工具、`search_tools` 与 Code Mode 以同一修订核对实际绑定。刷新后新增成员按[刷新规则](#refresh-tools)延后进入原生列表。

1. **分辨来源。** 只有同一 OIS、Host、通道、App 实例、底层 Action、执行范围且有效权限等价的成员才合并。执行范围包含工作区及其实际绑定。凭据、身份或参数限制带来不同权限时分别保留，不能把权限取并集。无法证明等价时分别保留。相同包名、路径、成员名或参数签名都不足以去重。
2. **选择入口。** 同一能力同时来自已选工作区与普通 Service 时，优先工作区。等价重复项只生成一份工具映射，保留候选出处和最终选用的 Service。未选中的工作区不压掉独立获授的普通 Service。当前调用的来源失效时不得偷偷改走另一入口。
3. **稳定命名。** 工作区使用独立的 `workspace_alias`，普通 Service 使用稳定的 `service` 别名，缺省采用 Service ID，可用 `service_aliases` 覆盖。`action` 取实际发布成员名，例如 `view_image` 发布为 `preview` 时使用 `loom-one_preview`。名称在当前目录必须唯一，冲突时标明具体来源并要求显式改别名。增减项目、重新排序或修改显示名不重命名原工具。原生名最多 64 个 ASCII 字母、数字、下划线或连字符。普通 Service 的搜索与 Lua 别名可更长。
4. **保持逻辑身份。** 模型名映射到 `<实例>.<Service>.<发布成员>` 及受信来源。OI 收到原 Service 和成员名。接入同一 Host 的项目 A 和 B 时，`loom-one_read_file` 和 `loom-oi_read_file` 分别指向不同实例。搜索和 Lua 按逻辑 ID 访问也必须经过本轮可用映射，不能绕过选择或权限。

| 工具来源 | 名称和默认使用方式 |
| --- | --- |
| 所选工作区的标准能力 | `{workspace_alias}_{action}`。获授且可用的标准成员默认进入 `tools[]`，也能用 `tools.call('loom-one_read_file', {path='README.md'})` 调用。可设置为仅 Code Mode。 |
| 所选工作区的扩展 App | 沿用工作区别名，默认只在 `search_tools` 中按需发现，经 `code_exec` 调用。 |
| 已选普通 Service、另授的管理成员 | `{service}_{action}`。例如 `search_tools({"query":"workbench_lookup"})` 后通过 `code_exec` 执行 `return tools.call('workbench_lookup', {query='启动报错'})`。Lua 也接受可用的逻辑 ID `office.workbench.lookup`。 |
| 发现与编排 | RA 内置 `search_tools` 和 `refresh_context`，可在同一 Run 重新发现已授权、已选用的工具。目标架构下，`code_exec` 绑定获准的 `code-mode` 执行入口。搜索结果以工具回执进入上下文，不改变本轮 `tools[]`。Goal 等其他机制按自身规则提供入口。 |

标准成员包括文件操作 `list_directory`、`find_files`、`search_content`、`read_file`、`write_file`、`edit_file`、`view_image`，终端操作 `exec_command`、`write_stdin` 和 `list_skills`、`read_skill`。配齐时每个工作区有 11 个标准成员。只读项目或只装其他兼容 App 的项目同样可以选用。按实际授权和调用模式装配，不能为缺失成员生成占位工具。

`search_tools({query?, toolset?, limit?, offset?})` 至少提供 `query` 或完整 Toolset ID。按名称、ID、说明或 Toolset 查找，默认返回 5 项，最多 20 项。每项包含 `id`、`name`、`toolset`、`description`、`parameters` 和 `direct`。有下一页时使用返回的 `next_offset`。

在[目标架构](../architecture/oi-integration.md#code-mode)中，`code_exec` 保留模型原生入口。其绑定独立于工作区的 11 个标准成员，不能递归调用自身。执行器不可用时标明原因，保留可用的直接入口，不把仅限 Code Mode 的工具提升为 `direct`。另行获授的程序管理 Action 可像普通 Service 成员一样按需搜索。发布后的程序同样适用来源去重和版本规则，比较执行范围时须包含程序身份、修订和依赖绑定。

## 一次调用怎样固定来源

- RA 在请求和上下文预览中列出本 Run 的工作区别名、对应 Host 和项目。Agent 通过工具名选定目标。RA 创建 ToolCall，复核当前权限，将 Service、成员、参数、预期来源和绑定修订交给所选 OIS。模型提供的路径、`session_id` 或工作区参数不能替代这份绑定。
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

列举返回的项目引用和游标须能核对原工作区与绑定修订，游标另绑定列举身份和筛选。RA 展示和保存引用时保留 OIS、Service 和成员来源。即使一个 Run 同时选择 A 和 B，也不能在 B 用 A 的引用读取同名项目包或续读 A 的下一页。范围不符时应在目标工作区重新列举。

## 默认随装本机 OIC

OI 可独立运行。RA 发行层可通过脚本手动部署，也可用 Docker Compose 自动部署，组合启动或复用已有 OIS。单机标准安装随附独立 OIC，内嵌 SDK 仅负责 RA 协议接入。管理员可在向导中将本机 OIC 与选定 OIS 配对，组合部署可在预授权范围内自动配对。Host 登记与发布、RA 消费分别授权。容器环境显示实际挂载范围。

本机和远端使用相同的本地静态工作区 Bundle。OIC 的通用安装库只按清单安装 `workspace`、`filesystem`、`shell`、`skills` 四个包，首次初始化唯一的 `workspace-manager` 实例。Workspace OIApp 创建默认项目，请求 OIC 为项目启动其余三个实例，并申请管理和执行两份发布。RA 从已配对的 OIS 自动发现获授权的发布。已有工作区管理入口且没有项目的 Host 仍可管理。

多 Pod 部署共享 RA 的连接、授权和选择，按同一规则刷新目录。每台目标 Host 独立安装一次，不随 Pod 创建本机工作区。重复启动、同步或扩容均不重建项目，也不重开已停用或删除的默认项目。

<a id="legacy-selection"></a>

## 现有工作区与迁移

仅供已有部署核对旧绑定。新部署使用[多选](#selection)和[版本化用途声明](#catalog)，不按旧单选字段编写客户端。[Run 的选择与来源快照](../../../src/catalog/run_selection.rs)

### 旧部署的自动发现

当前连接按 `auto_workspaces` 和 `workspace_owner` 更新账号候选，新建连接默认每 5 秒同步。旧目录含 `workspaces` 固定项目时，[目录适配器](../../../src/catalog/oi_workspace.rs)仍有显式识别分支。旧记录可能出现按 Host 聚合的 Service、`workspace_ref` 和 `{host}_{action}`，不可据此推断新版工作区、管理权或服务归属。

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

### 升级时保留的行为

- 旧单选迁移为单元素集合，显式清空保持空集，未设置的默认值沿用原语义。保留原 Agent 的 Service 范围和既有 Session 实际可用的选择，不能借升级自动扩权。新旧视图并存时，插件须依据管理 App 提供的明确映射与 OIS 核验的实际来源确认新旧身份，才能合并。
- 优先沿用不冲突的既有工具别名。旧项目共享同一 Host 前缀而需要同时使用时，先为各项目明确不同别名。无法确定映射时显示待确认，不按名称、路径或列表顺序猜测。手工发布的普通 Service 保留原用途。原有直连 MCP 需在 OI 侧发布，再依真实来源重新核验授权。
- 在途 Run、已保存的 ModelCall、ToolCall 和 OI 回执保留原来源与名称，旧绑定失效时不能重放到新实例。历史项目 Skill 引用若只包含 `root_id/包名` 且无法验证项目归属，要求从目标项目重新列举。

## 验收

[Windows 安装 Browser 与同一 Run 验证](../goals/oi-http-workspaces.md#windows-bundle) · [MAC-WS-01 与跨仓补充检查](../goals/oi-http-workspaces.md#mac-ws-01)覆盖真实 macOS Host 的双项目交错读写、同名 Skill、单会话多选、同源去重、授权变更和恢复。验收分别记录目录快照、对模型实际暴露的工具、ToolCall、OI 调用号、实例与实际目录。历史单选用例保留为回归基线。
