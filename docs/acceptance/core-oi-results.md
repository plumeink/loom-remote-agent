# 2026-12-12 三仓联验记录

[复现命令与前置条件](core-oi.md) · [部署方式](../../deploy/README.md)

以下 ID 来自临时测试库，用于识别同一次执行，不能在生产 WebUI 中检索。测试使用隔离凭据。模型由脚本产生可重复的调用，微信、Today Use 和规则处理由夹具模拟。Windows、Debian 虚拟机、Chrome、Browser 自带的 Chromium、OIS、OIC、数据库和网络请求均实际运行。

## Windows 安装和打开网页

在 Windows 上以 `canfuu-windows` 身份启动独立测试 OIC，用预置的受限通道配置接入测试 OIS。起始设备没有 Browser、Registry 或工作区。测试单独准备 Code Mode 执行器。OIS 和安装源通过 HTTPS 提供服务，设备使用 WSS。客户端仅在临时环境内信任测试 CA。

1. 同一 Run 执行 `plan_install`，浏览器核对目标 Host、来源、包摘要、两个待发布成员及 Agent 和 Session 范围。停止发起进程，换另一个 HOME 完成批准。
2. 模拟审批响应丢失后重交。只执行一次安装，OIS 调用记录的消息号、请求号与回执关联一致。自动选入发起 Session，另一个 Session 和 Agent 默认选择保持原状。
3. `refresh_tools` 后在原 Run 查到 Browser，由 Code Mode 使用 Browser 创建的会话打开页面。核对一次 `open_tab`、实际标签页、导航状态与最终 URL。撤 Agent 授权后原会话不能调用，撤 Service 后 OIS 拒绝新请求。 这里保留测试当时的工具名，当前调用见 [`refresh_context`](../spec/reference/agent-management.md#refresh-context)。

| 记录 | 实测值 |
| --- | --- |
| Browser 包 SHA-256 | `48d59af24f841b19d1e6a1eace56bc4de6df2f5038d1649cd13eaddb9f73d882` |
| Run | `run_d961c1a76509473888d8aa95542654ed` |
| 安装 ToolCall | `tool_call_97735d87cf1c42fb9444f9e77463e5c3` |
| OIS 调用 | `call_88ba0da718c3ec5b2a88a01e71882589` |
| Browser 标签页 | `r_0f71969b-5aad-4662-8611-fde7484f21a0` |
| 导航 | `https://github.com/`，HTTP 200，`committed` |

## 故障恢复与隔离

| 验收 | 结果与定位 |
| --- | --- |
| 旧 HOME 升级 | 使用升级前构建和新版程序，分别在分发前、提交后确认前中断。SQLite 和 Redis 四种组合均通过，旧 Lua 插件继续工作。见 [upgrade_e2e.py](../../tests/upgrade_e2e.py)。 |
| 连接换主 | `ses_59a10cd19e5942ab8c506ebe3b78e619` 第一次由 OIS-B 派发。更新文件，设备改连 C，第二次由 C 返回新内容。两个 Run 分别为 `run_eb61e3b087b94023a4cc0afccf023f63` 和 `run_3f6e12245aa7435fa23469e1eda39208`。 |
| 反向交办 | RA 在收件提交后、发回执前退出。另一实例补回原 `del_94d2dc01d1444033ada21028982b65f7`，重复决定没有产生第二份交办。授权撤回后旧主体被拒。 |
| 事件与订阅 | 两次消息均到达现有 v1 Action。一次规则命中，产生一份 `del_8031a44eab5f460fa39116908d3c6206` 和一个 `run_31caba2762b44a568bc0a25a2c573431`。重复上报未重复执行，两个越权 SSE 订阅均被拒。 |
| 程序修订 | 先用模拟依赖试跑，再发布并读两个真实文件。`run_d0aebd39446e4bc282b8234e2e828fdd` 保留原修订，`run_8f49a8e8788a44f783b5f584484b6edc` 使用第二版。下架后旧会话不再看到程序。跨域拒绝结果共享时只执行本域读取。 |
| 多副本 | 三个独立 RA 进程，共用 PostgreSQL 和 Redis，各用独立 HOME。Chrome 通过同一地址登录 A、向 B 提交事件、在 C 交办及观看流。在收到首段时停止 C，浏览器带游标向 A 补读，新标签页只显示一份完整答复。另测上传图片、Note、登出、工具和插件修订、停止与迟到回执。见 [浏览器联验](../../tests/cluster_browser.py) 和 [副本测试](../../tests/acceptance_cluster.py)。 |
| 多工作区 | Debian Compose 和 Windows 在同一 Session 向各自项目写同名文件。`run_17af9992ae3646afa16e8c472bffa1a4` 的 direct、搜索、脚本调用均对应正确来源。移除 Windows 后 `run_226c625bce6541bfa45fb9c339979cd6` 仅保留 Linux 选择，旧记录仍可查。 |
| 部署 | OI 独立安装、重复初始化和 Compose 通过。RA 手动组合启动、复用已有 OIS、停用后重启和 Linux 组合 Compose 通过。验证的 Linux 组合使用预构建二进制，测试环境复用本地基础镜像。 |

## 回归结果

| 测试 | 结果 |
| --- | --- |
| Core Rust | 7 项通过，含 Go 互通与真实存储用例 |
| Core 与 OI Go | 两仓全量测试及 `go vet` 通过。跨副本取消修复后，重连测试在本地连续通过 65 次，在 PostgreSQL 与 Redis 上连续通过 18 次 |
| Code Mode | 4 项 Rust 测试通过，另完成跨 OIS 及发布修订联验 |
| RA Rust | 65 项通过，含需要 Redis 的用例 |
| RA Python 验收 | 最后一轮 109 项中通过 107 项、跳过 2 项、失败 0 项，含 6 项多副本用例 |
| 旧 HOME、浏览器和部署 | 4 项升级测试通过。Chrome 跨进程断流、Windows Browser 安装、手动部署、已有 OIS 复用及 Compose 测试单独运行 |

## 覆盖边界

- Core 同时验证 Rust 与 Go 的双向互通、签名和路由，覆盖 SQLite、PostgreSQL 与真实 Redis。Chat 使用独立的零插件验收宿主验证收发、重启、离线补读、顺序、去重和撤权。
- RA 默认构建用于原生调用和安装联验。历史 MCP 及旧执行器回归另用 `legacy-fixtures` 调试产物。两项依赖在线 DeepSeek 凭据的历史用例未执行。
- 多副本验证使用独立系统进程和反向代理。未使用 Kubernetes、生产站点、日常 OIC 配置或真实聊天账号。此记录不包含生产部署和负载容量评估。
