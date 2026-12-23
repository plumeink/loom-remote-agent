# Windows 设备接入联验

[部署和命令](../../deploy/README.md) · [目标](../spec/goals/oi-http-workspaces.md#device-join) · [接口与权限](../spec/reference/oi-http-workspaces.md#device-join)

## 2026-12-23 本机隔离验证

两仓均为 `codex/device-join` 工作树。Windows 原生启动 RA、OIS、服务器 OIC 和 Code Mode，使用测试用 Redis 协议服务。浏览器运行 Chrome，模型由测试服务指定工具序列。下载、配对、应用安装、发现、会话创建与文件操作走实际产品路径。本轮使用已有 Code Mode 可执行文件。未启用 Registry。

[浏览器脚本](../../tests/device_join_windows.cjs)从管理员网页获取一次性命令，交给 Windows PowerShell 5.1。在独立的空用户目录、应用数据和临时目录执行，只向 PATH 提供 Windows 系统目录和自带 PowerShell。测试通过标准输入选择含中文和空格的项目路径，文件只读，允许 Skills，关闭 Shell 与登录自启。

[端到端断言](../../tests/device_join_windows.py)已通过以下检查。

- 命令自动下载和校验客户端包。完成后临时邀请文件已移除。网页显示工作区就绪，能从新建会话弹窗勾选该目录并创建 Session。
- 项目有读取和 Skills，未开放文件写入、Shell 或 Host 管理。原 Session 未增加工作区。其他 Agent 的目录不显示此设备，指定该工作区创建会话返回 403。
- 直接读取和 Code Mode 调用都读回了目标目录中运行时生成的随机内容。停止 OIC 后目录下线，重新启动后只出现一个相同项目。改写探针文件后，原 Session 读回新值。

OI 独立的 `TestJoinWorkspaceCLI` 使用 TLS 和测试信任根，分别核对只读、允许写入、可选 Shell 与 Skills 的发布成员，并在移除邀请文件、重启客户端后复查。复跑时在 OI 仓库设置 `OIC_TEST_WORKSPACE_BUNDLE` 为已构建的 `workspace-bundle/bundle.yaml` 绝对路径，执行 `go test -count=1 ./internal/integration -run TestJoinWorkspaceCLI -v`。未设置变量时该测试会跳过。

## 回归与限制

- OI 关闭邀请、独立启动并用标准配对接入 OIC 后，两个工作区可读文件、执行命令、查询 Skills。另行验证了 RA 复用既有 OIS。没有启动生产部署或改动现有设备。
- RA 单元测试 158 项通过，另 1 项 Redis 用例在独立测试服务上单独通过。OI 在设置上述 Bundle 路径后执行 `go test -p 1 ./...`，复跑时 12 个含测试的包均通过。
- OIS 并发联验期间出现过 SQLite 锁等待和跨副本投递确认超时。后者在全仓运行时也出现过一次。在未改动的 OI 基线 `1e80b05` 单独运行 `TestUnconfirmedWorkerDeliveryMovesToNewOwnerAfterRotation` 五次，其中一次同样在第 103 行得到 `delivered_unconfirmed`。本次保留原超时、重试和断言，不把复跑通过视为该问题已解决。

## 待完成的跨机验收

本轮 WebUI 链路使用同机回环。另一台新装 Windows x64 设备、原生选择器的人工操作、实际登录自启和跨机反向代理需要独立验收。

1. 按部署说明准备可访问的 RA 与 OIS 入口，确认目标设备仅有系统自带的 PowerShell。为避免误读服务器目录，在目标电脑准备独有的测试文件。
2. 网页点「添加设备」，复制命令，在目标设备执行。按回车调出文件夹选择器，选中测试目录。先取消确认，核对没有接入。再使用新邀请完成接入并选择登录自启。
3. 网页就绪后创建 Session，勾选新工作区，读取测试文件。让 Windows 重新登录后再次阅读已修改的文件，核对身份、选中项与权限不变。禁用登录自启后再次登录，检查不再自动连接。
4. 单独关闭 OIS 邀请并停止 RA，用普通 OIC 接入独立 OIS，验证手动安装 Bundle、发布和已授权执行仍可用。
