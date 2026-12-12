# Core、OI 与 Remote Agent 联验

用于维护跨仓库的可运行用例。测试使用单独的账号、状态目录、PostgreSQL 与 Redis，模型按脚本生成确定的工具请求。OIS、OIC、WebUI、工具进程、数据库和浏览器执行真实操作。运行这些用例不需要模型供应商的密钥。

本轮实测数据和限制见[联验记录](core-oi-results.md)。

## 环境和构建

将 `loom-core`、`loom-oi`、`loom-remote-agent` 放在同一父目录。安装 Rust、Go、Python 3.11+ 和 Node.js。先按照 [部署说明](../../deploy/README.md) 构建平台发行包，或从 RA 仓库执行下面的 PowerShell 命令。`$env:LOOM_TEST_PG` 指向一次性 PostgreSQL 数据库，`$env:LOOM_TEST_REDIS_URL` 指向独立 Redis。用完可丢弃这两份测试数据。

```powershell
$ra = (Get-Location).Path
$oi = (Resolve-Path ../loom-oi).Path
$out = Join-Path $env:TEMP ("loom-" + (New-Guid))
python scripts/build_release.py --out $out --package --oi $oi
$bin = Join-Path $out release
$env:LOOM_TEST_BIN = Join-Path $bin loom-harness.exe
$env:LOOM_TEST_POSTGRES_URL = $env:LOOM_TEST_PG
$env:LOOM_DATABASE_URL = $env:LOOM_TEST_PG
$env:LOOM_REDIS_URL = $env:LOOM_TEST_REDIS_URL
$fs = Join-Path $bin apps/filesystem/app.yaml
$mode = Join-Path $bin code-mode/app.yaml
```

对本地无 TLS 的 PostgreSQL，给 Go 客户端的测试 URL 指定 `sslmode=disable`。不要让服务共享测试用的登录密钥。旧版本兼容测试另用隔离环境。

## 验收路径

| 要检查的行为 | 入口与判据 |
| --- | --- |
| 同一命令重试、跨域乱序、停止后收到结果 | `cargo test --locked -- --include-ignored`，见 [原生调用测试](../../src/store/native/tests.rs)。在事务提交前注入写入失败，核对 ToolCall、发件箱和对账条目同时回滚。 |
| 多副本共享登录、图片、Note、配对与流 | `python -m unittest discover -s tests -p acceptance_cluster.py -v`。三个独立进程使用不同的本机 HOME，在同一数据库和命名空间读写。按游标从另一副本恢复流。两条旧 MCP 任务的恢复用例单独使用下方的兼容构建。 |
| 浏览器跨副本断流 | 设置下文的 Playwright 和 Chrome 环境变量，运行 `python tests/cluster_browser.py`。一个临时反向代理把登录交给 A、事件交给 B、交办和首次流交给 C。浏览器显示前半句后停止 C。只有浏览器带游标重连到 A，测试模型才继续输出。新标签页仍只有一份完整答复。 |
| 旧 HOME 升级 | `LOOM_TEST_OLD_BIN` 指向升级前的可执行文件，`LOOM_TEST_BIN` 指向新版，运行 `python tests/upgrade_e2e.py -v`。本地总线与 Redis 分别在分发前、业务提交后但确认前中断。新实例沿用原插件和订阅进度。 |
| 独立启动和组合部署 | `python tests/deployment_e2e.py --bundle $bin`。先部署完整实例，再用另一份 RA 状态复用原 OIS。核对 HOME 的修订、Shell 和文件操作、Skills、停用和重启。Compose 的同类测试见 [容器探针](../../tests/compose_smoke.py)。在同一 OIS 上再接入名为 `windows` 的 Windows 工作区，用 `--mixed` 比对两台主机的同名文件、管理入口、同一 Run 内的搜索和脚本读取，以及下一 Run 移除工作区的结果。 |
| Windows 重连 | `python "$oi/scripts/e2e/replica_ra.py" --ra $ra --bin $bin --filesystem $fs --code-mode $mode`。OIC 由 B 切换到 C 后，原 Session 读到更新后的内容。 |
| 反向收件与 HOME | `python "$oi/scripts/e2e/sdk_ra.py" --ra $ra --ois "$bin/ois.exe" --failover`。在已落库、回执未发送的时刻断开首个 Pod。另一个 Pod 补发同一 Delivery 的回执。校验旧修订、越界路径、未授权资源和撤权请求被拒绝。 |
| 微信事件分流 | `python "$oi/scripts/e2e/sdk_ra.py" --ra $ra --ois "$bin/ois.exe" --events "$bin/oic.exe"`。两台测试 OIC 上的夹具分别模拟微信、Today Use 及规则处理。原 Action 接收两条不同的消息。只有报错交给 RA，重投不会多建 Run。 |
| 程序发布、同域和跨域委托 | `python tests/cross_ois_e2e.py --bin $bin --filesystem $fs --code-mode $mode`。先用模拟依赖测试，再发布程序并在两个 Run 中读取真实文件。第二次使用新修订，第一次的回执仍保留原修订。下架后旧 Session 不再能使用该程序。跨域子调用在原 Run 审批，撤掉结果共享授权后不派发远端读取。 |
| Browser 安装、授权及刷新 | 见下一节。同一次安装中断后可接手。已完成的安装不因审批回包丢失再次执行。 |

## 在真实 Windows 设备验证 Browser

准备受信 Browser 的平台包，`$archive` 指向 ZIP 文件。安装 Playwright 或令 `LOOM_PLAYWRIGHT_MODULE` 指向其 Node 模块，`LOOM_BROWSER_EXECUTABLE` 指向用于检查 WebUI 的 Chrome。选择独立的 Browser 状态目录。`--tls` 使用 PATH 中的 OpenSSL 生成一次性测试 CA，只在本轮测试进程中信任它。测试用临时 OIC 以 `canfuu-windows` 注册到测试 OIS，不会更改日常工作区或开机设置。

```powershell
python tests/oi_install_browser_e2e.py --native --ui --tls --bin $bin --archive $archive --state "$out/browser-state" --temp $out
```

核对安装包的 SHA-256、管理 Action、Agent 和 Session 选择范围。停止第一个 RA 进程，由另一个进程批准。重试丢失响应的审批后仍只安装一次。现有 Run 调用 `refresh_context({"scopes":["tools"]})`，通过已授权的浏览器打开 GitHub，并核验标签页 ID、HTTP 200、导航已提交及最终地址。先撤 Agent 授权，再撤 OIS 发布，分别核对拒绝结果。

## 区分兼容夹具和交付程序

在新终端运行历史回归，保留 `LOOM_TEST_PG` 和 `LOOM_TEST_REDIS_URL`，清除前面为部署测试设置的 `LOOM_DATABASE_URL` 和 `LOOM_REDIS_URL`。多副本用例自行选择数据库，单机用例使用各自的临时 SQLite。历史 MCP/本地执行器测试使用 `cargo build --features legacy-fixtures` 的调试产物。将其复制到单独目录，指向 `LOOM_TEST_BIN` 和 `LOOM_TEST_BINARY`，并设置 `LOOM_TEST_LEGACY_FIXTURES=1`，再运行 `python -m unittest discover -s tests -p "acceptance_*.py" -v`。两项历史在线模型测试仅在提供 DeepSeek 测试凭据时执行。发行构建使用默认特性，不能把兼容测试产物打包。

默认运行时保留 Agent、Note、发现、刷新和审批等宿主工具。Code Mode 的 Lua 在授权的 OIC 侧执行。配置逻辑 HOME 时，只发布授权清单中 Agent 的 `agents/<id>/agent.yaml`。文件名按逻辑资源解析，读写不会把 Pod 根目录或数据库暴露给调用者。
