# 启动 Remote Agent 与 OI

这份发行脚本负责初始化和启动。RA Server 管理 Agent、对话和上下文，OIS 管理授权与路由，独立 OIC 运行工作区和 Code Mode。Core 随各进程加载。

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

OIS 的独立管理员凭据位于 OIS 容器 `/var/loom/ois/admin-token`，本地信任根为 `/var/loom/ois/ca.pem`。OIS 默认服务地址面向 Compose 网络。外部设备接入时请使用设备可达的 HTTPS 地址与匹配的证书，并按 OIS 配对流程单独确认权限。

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
3. 检查 `ra-home` 时只使用已发布的逻辑路径 `agents/assistant/agent.yaml`。写入须带上读取时的 `expected_revision`。工作区文件和 RA 的配置由不同接口管理。
4. 若看不到 Code Mode，请检查 OIC 上的 `code-mode` 实例、`execute` 的发布和委托授权，以及 RA 的原生连接。缺少模型时可先登录并检查目录，再配置模型。默认不会把任意主机的安装权授给初始 Agent。

源仓库中的 `tests/deployment_e2e.py` 验证实际部署、复用、逻辑 HOME 与工作区。`tests/oi_install_browser_e2e.py --native` 使用真实 OIS、OIC、浏览器和两个不同 HOME 验证安装审批、当前 Session 生效、撤权及跨实例继续运行。执行这些测试前使用独立的测试数据库和 Redis。
