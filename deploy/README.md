# 启动 Remote Agent 与 OI

这份发行脚本负责初始化和启动。RA Server 管理 Agent、对话和上下文，OIS 管理授权与路由，独立 OIC 运行工作区和 Code Mode。Core 随各进程加载。

## 受管部署的目标边界

RA 保留本页的独立发行入口、就绪检查和[副本接管](../docs/spec/architecture/runtime.md)。多项目环境可交给 [Loom DevOps](https://github.com/wyw-ai/loom-devops-use) 管理版本、切换和恢复。同一目标移交后，原安装入口不得并发替换受管副本。跨服务组合维护升级顺序和联验，RA 不内置发布器。

维护 Agent 按授权复现问题、修复代码或请求部署。工作区写入、生产发布和目标 Service 调用分别授权。发布受理后保存操作标识，发起 Session 断开时由目标执行者继续已核准的步骤。重连后先查原结果。验收时中断发起请求的 RA 副本，核对同一操作、其余副本、Session 接续和工作区访问，再单独验证发布失败后的恢复。

## 自动部署

源码构建时将 `loom-remote-agent`、`loom-core` 和 `loom-oi` 放在同一父目录下，从 `loom-remote-agent` 执行。使用 Linux 预构建发行包时，从包含 `compose.yaml`、`scripts` 和 `release` 的发行目录执行同一命令。

```sh
docker compose up -d --build
docker compose ps
docker compose logs --tail=30 ra
```

Compose 初始化 PostgreSQL、Redis、OIS、OIC、RA 和 WebUI。数据库、Redis 数据、凭据与项目使用持久卷。RA 和 OIS 各有自己的数据库账号，原生调用使用单独的 Redis Stream 授权，HTTP 目录校验 OIS 实例与私有 CA。首次启动前可以设置以下变量。

| 变量 | 作用 |
| --- | --- |
| `LOOM_PROJECTS` | 指定允许 OIC 使用的项目父目录，使用宿主机绝对路径。默认使用独立卷 `projects`。 |
| `LOOM_WEB_PORT`、`LOOM_OIS_PORT` | 分别映射本机回环端口，默认 `7331`、`25220`。 |
| `LOOM_MODEL_ROUTES`、`LOOM_DEFAULT_MODEL` | 模型配置与默认模型。也可以设置 `DEEPSEEK_API_KEY` 使用内置路由。 |

访问 [WebUI](http://127.0.0.1:7331/webui/)。在本机私密终端查看初始管理员凭据，登录后妥善保管。请勿把输出贴到日志或聊天中。

```sh
docker compose exec ra cat /var/loom/ra/admin-token
```

OIS 的独立管理员凭据位于 OIS 容器 `/var/loom/ois/admin-token`，本地信任根为 `/var/loom/ois/ca.pem`。OIS 默认服务地址面向 Compose 网络。

## 在网页添加 Windows 设备

首次联合部署会准备受限的邀请签发权限和 Windows x64 接入包。接入包只包含 OIC 和 Workspace Bundle，不依赖 Registry、Git、Go 或 Python。Code Mode 继续使用联合部署的执行服务。

**跨电脑访问**　为 RA 服务配置两个从目标设备可达的地址，使用受信任证书和独立域名，不带路径。例如在启动 Compose 的环境里设置以下变量。

```dotenv
LOOM_RA_PUBLIC_URL=https://ra.example.org
LOOM_OI_PUBLIC_URL=https://oi.example.org
```

让反向代理将前一个域名转发到 RA，允许下载 `/api/oi/downloads/oic-windows-amd64.zip`。后一个域名转发到 OIS，保留配对接口与 WebSocket 升级。内网的服务名和容器回环地址无法用于第二台电脑。原生同机调试可使用自动配置的 HTTP 回环地址。

1. 管理员打开「设备与工作区」，选择 Agent，点「添加设备」。该 Agent 需要启用官方 OI 集成、自动同步和自动接入工作区，工作区策略允许新目录。受限策略会保留原范围。
2. 在目标电脑打开 Windows PowerShell 5.1，粘贴网页生成的命令。邀请十分钟内有效，仅可兑换一次。请勿转发或写入共享脚本。下载后会核对 SHA-256。
3. 输入目录绝对路径，交互终端也可按回车打开目录选择器。确认名称、写入、Shell、Skills 与登录自启。默认仅允许读取。启用 Shell 需要 PowerShell 7，命令继承当前系统账户的权限，可能访问所选目录之外的文件。
4. 等网页显示工作区就绪，点「新建会话」选择刚授权的目录。无需手工刷新、注册服务或修改已有 Session。其他设备各生成一张新邀请。

设备配置在 `%LOCALAPPDATA%\Loom\devices\<host-id>\oic.yaml`，使用同一安装目录内的 `oic.exe --config <配置文件> autostart disable` 取消登录自启，使用 `oic.exe --config <配置文件> stop` 停止当前进程。

**已有部署和外部 OIS**　复用既有配置时不会自动增加授权。`--reuse-oi` 保留外部 OIS 的独立运维权限。需要邀请时由 OIS 管理员按 [OI 受托设备邀请](https://github.com/wyw-ai/loom-oi/blob/main/docs/spec/reference/packages.md#device-join) 配置，指定已绑定的消费凭据，并将专用签发凭据分别注入 OIS 的 `OI_JOIN` 和 RA 的 `LOOM_OI_DEVICE_ISSUER`。将对应版本的 `oic-windows-amd64.zip` 放在 RA 发布包根目录，启动脚本自动计算校验值。直接启动二进制时还需配置 `LOOM_OI_WINDOWS_ARCHIVE` 与 `LOOM_OI_WINDOWS_SHA256`。使用 `per_subject` 的既有部署请先查看[主体契约与同步升级](../docs/spec/reference/oi-http-workspaces.md)。

**复测**　Windows 开发机准备 Node.js、playwright-core、Chromium 和独立 Redis，设置 `LOOM_REDIS_URL`，可用 `LOOM_PLAYWRIGHT_MODULE` 和 `LOOM_BROWSER_EXECUTABLE` 指定模块与浏览器路径，在 RA 仓库执行 `python tests/device_join_windows.py --bundle <Windows联合发布包目录> --artifacts <截图目录>`。测试使用实际浏览器、Windows PowerShell 和全新 OIC 身份，模型由确定性测试服务代替。跨机验收另用未安装过 OIC 的 Windows 电脑，经上面的两个 HTTPS 地址和目录选择器复测。

`docker compose stop` 可停止整套服务。再次启动保留卷、授权、工作区和先前的停用选择。不要在需要保留数据时删除卷。当前组合以单份 RA 服务启动。多 Pod 需部署一致的数据库、命名空间、Redis、可信身份与模型配置，不能在每个 Pod 重复执行独立部署初始化。

## 手动部署

已下载当前平台完整发行包时，可跳过构建。源码构建需要 Python 3.11+、稳定版 Rust、C 工具链和满足 OI `go.mod` 的 Go。构建使用临时 Go 工作区，不修改开发者的 `go.work`。

```sh
python scripts/build_release.py --out target/loom-release --package
cd target/loom-release
```

手动启动需要先准备独立的 Redis 6.2+ 实例，设置 `LOOM_REDIS_URL`。单机不指定 `LOOM_DATABASE_URL` 时使用 SQLite。若使用 PostgreSQL，设置 `LOOM_DATABASE_URL` 为可用数据库地址，并可通过 `OIS_DATABASE_URL` 为 OIS 分配独立数据库。可分别设置 `LOOM_PEER_REDIS_URL` 和 `OIS_REDIS_URL`，让跨部署调用和 OIS 使用各自的 Redis 凭据。

```sh
python scripts/deploy.py --bundle release --state .loom/deployment --workspace .loom/projects
```

脚本在回环地址启动 OIS、OIC 和 RA，使用独立的工作目录和安装记录。`--ois-port` 与 `--bind` 可调整监听地址。首次建好后从 `.loom/deployment/ra/admin-token` 读取管理凭据。按 Ctrl+C 停止脚本本次启动的进程。重跑时使用相同目录、端口、授权和后端，切换部署应选择单独的状态目录。请将状态目录放在仅自己可读写的位置，特别是在 Windows 的共享磁盘上。

## 可选的 Agent 管理与文件维护

全新联合部署默认不发布 `remote-agent` 和 `ra-home`。Agent 维护自身使用 RA 内置的 `loom.self`，不需要给它开放管理 Service。要让一个 Agent 操作其他 Agent，首次启动时可把以下策略保存为 `management.json`。示例只允许 ID 为 `assistant` 的调用者读取 `research` 并修改其简介。

```json
{
  "caller_agents": ["assistant"],
  "agents": ["research"],
  "actions": ["get_agent", "update_agent"],
  "read_fields": ["name", "description"],
  "fields": ["description"]
}
```

手动部署时提供策略文件。Compose 部署改用 `LOOM_RA_MANAGEMENT` 传入 JSON 原文。两种方式任选其一。

```sh
python scripts/deploy.py --bundle release --state .loom/deployment --workspace .loom/projects --ra-management management.json
```

```sh
LOOM_RA_MANAGEMENT="$(cat management.json)" docker compose up -d --build
```

1. 启动脚本将获准的成员逐个绑定到 RA 的 SDK 通道 `ra-main` 和 OIS 的普通 Service。签名密钥只在已配置的两端使用。启用主体透传的 peer 不参与消费端密钥自动分发。
2. 在 WebUI 创建目标 `research`，使用真实的 Agent ID。给 `assistant` 授权并绑定 `remote-agent`，为新会话选中该 Service。发布策略、Agent 授权和 Session 选择都需要满足。名称、模板和知道工具名都不授予权限。
3. 让 `assistant` 用 `search_tools` 查找 `remote-agent_get_agent`，经 Code Mode 读取 `research` 的修订。修改简介时调用 `remote-agent_update_agent`，带上 `agent_id`、`expected_revision` 和 `patch.description`。从 WebUI 读回结果，确认没有改动其他字段。代码无需携带调用者身份。
4. `actions` 和 `caller_agents` 必须显式列出。按需指定 `agents`、可读字段 `read_fields`、可修改字段 `fields`、`plugins`、`packages`、`models`。允许创建后继续管理由同一调用者创建的 Agent，还需开启 `allow_created_agents` 并分别授予所需 Action。可以在 `delegate` 中固定新 Agent 的 `grants`、`allowed_workspaces`、`workspace_policy` 和 `self_management`。例如 `"delegate":{"self_management":{"enabled":true,"fields":["description"]}}` 允许新 Agent 修改自身简介。完整参数见[管理契约](../docs/spec/reference/agent-management.md#actions)。
5. 联合部署如需发布 `install_plugin`，须同时列出允许的 `packages` 并以 `source_digests[包名][版本]` 锁定已审核的 `source` 对象。摘要为 RA 对该对象序列化后计算的 SHA-256 小写十六进制字符串。另在 `plugins` 授予同名实例时，安装会创建禁用的实例。要启用它还需 `update_plugin`、`fields` 中的 `enabled` 和当前实例修订。

已有维护脚本需要按文件读写 `agents/assistant/agent.yaml` 时，另加 `--ra-home` 或设置 `LOOM_RA_HOME=1`。新部署的独立凭据存放在 `<状态目录>/ois/home-token`，Compose 对应 OIS 容器中的 `/var/loom/ois/home-token`。不要把该凭据交给模型。维护脚本读取 `revision`，写入时提供 `expected_revision`，配置冲突后先重读。该入口不属于项目工作区。

首次初始化会保存 `ra/exports.json` 及匹配的 `ois/ois.yaml`。重启读取已保存的发布策略，移除启动参数不会撤回授权。已有部署缺少发布策略、两端的受管 Service 或 RA 连接配置不一致时，联合初始化会报错停止。请恢复配套的策略和配置，或用新的状态目录显式初始化。脚本不会从 OIS 反推授权，`ra-home` 只使用独立的 `OI_HOME` 凭据。

变更已部署的范围时同步审查 RA 入口和 OIS 成员、凭据及授权，切换到主体透传前轮换曾由自动配对分发的签名密钥。`--reuse-oi` 不改外部 OIS，须由管理员在双方分别配置后接入。

## 复用已有 OIS

准备好已配对的消费身份。提供 `LOOM_OI_LOCAL_URL`、`LOOM_OI_LOCAL_INSTANCE_ID`、`LOOM_OI_LOCAL_WORKSPACE_TOKEN`，按需提供 `LOOM_OI_LOCAL_OWNER` 和 `LOOM_OI_CA_FILE`。地址应使用 HTTPS 或本机回环。消费身份只能看见已授权的目录。原生连接需要 OIS 支持已授权的 Core 配对，或提供 `LOOM_OI_PEERS` 及其引用的密钥、Redis 地址和凭据变量。管理员令牌不能代替消费凭据。

- 手动方式可在构建时加 `--reuse-oi` 仅生成 RA，再执行 `python scripts/deploy.py --bundle release --state .loom/existing --reuse-oi`。
- Compose 方式把这些变量及后端、模型配置放入私有文件 `.loom/paired/ra.env`，执行 `docker compose -f compose.reuse.yaml up -d --build`。私有 CA 可放在 `.loom/paired/ca` 下，容器内文件名为 `/run/loom-ca/<文件名>`。使用从容器内可达的地址。

两种方式只启动 RA。未指定 RA 自身的数据库和事件队列时使用本地 SQLite。跨部署调用仍使用 OIS 已授权的原生通道。它们核对已登记的 OIS 身份并查看可用目录，保留现有 OIS 与 OIC 的配置。不再使用该 OIS 时，先撤销不需要的凭据和授权。

### 一个 OIS 上有多组消费凭据

已有插件迁移时保留插件 ID 和 Service ID，把插件的 `transport` 设为 `oi-http`，`ois_instance_id` 填真实实例 ID。工作区仍用原默认连接。若同一插件下的 Service 分属不同消费身份，可给 `LOOM_OI_PEERS` 增加独立别名。每个别名与默认连接使用相同的 `origin`、`realm` 和 `endpoint`，并在 OIS 配置各自的 `peer`、密钥和消费凭据。将 `LOOM_OI_SERVICE_PEERS` 设置为以下结构的 JSON。

```json
{"ois_id":{"existing-plugin":{"files":"files-scope","messages":"messages-scope"}}}
```

以上三层键依次为真实 OIS 实例 ID、插件 ID、Service ID。该插件只同步显式列出的 Service，按别名分别认证。缺凭据或撤销授权时拒绝调用，切换映射后要刷新工具。未列出的插件仍使用原连接。只在允许执行器处理对应结果时，才将别名加入执行器所属连接的 `share_with_executor` 列表。迁移前先备份 HOME，核对更新前后的工具 ID 和 Agent 授权。

## 首次核对

1. 新建部署会在独立 OIC 安装 Code Mode，再由 Workspace Bundle 创建 `local` 项目。已有部署只读取可见项目。启动输出分别报告目录中的执行器、项目和模型配置。目录可见不代表 Agent 已获授权或执行器可运行。
2. 登录后选择初始 `assistant`，新建 Session 并选择 `local`。模型可用时，让它通过 Shell 写入一个测试文件，再用文件工具读取。新增第二个项目后，可在同一 Session 分别读取两边的同名文件。
3. 显式启用 `ra-home` 后，检查时只使用已发布的逻辑路径 `agents/assistant/agent.yaml`。写入须带上读取时的 `expected_revision`。工作区文件和 RA 的配置由不同接口管理。
4. 若看不到 Code Mode，请检查 OIC 上的 `code-mode` 实例、`execute` 的发布和委托授权，以及 RA 的原生连接。缺少模型时可先登录并检查目录，再配置模型。默认不会把任意主机的安装权授给初始 Agent。

源仓库中的 `tests/deployment_e2e.py` 验证实际部署、复用、逻辑 HOME、工作区，以及通过 Code Mode 发现、读取、新建和修改 Agent 与拒绝越权写入。指定 `LOOM_DATABASE_URL` 时还会启动独立 HOME 的第二个 RA 进程，核对修改、新建和会话、Run、事件查询结果。`tests/oi_install_browser_e2e.py --native` 使用真实 OIS、OIC、浏览器和两个不同 HOME 验证安装审批、当前 Session 生效、撤权及跨实例继续运行。执行这些测试前使用独立的测试数据库和 Redis。
