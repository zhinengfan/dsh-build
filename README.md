# dsh-build

![dsh-build 终端插件，支持恢复会话、检查改动和审批命令](docs/assets/hero.svg)

dsh-build 是为终端编程用户独立维护的 DeepSeek Harness (DSH) 非官方界面插件。项目与 DeepSeek、xAI 均无官方关联。

| 想做什么 | 入口 | 界面反馈 |
|---|---|---|
| [继续对话](docs/Reference/sessions.md) | 按 `Ctrl+R`，或在空输入框中输入 `/resume` | 打开会话列表，可按项目筛选。`Ctrl+R` 保留草稿。 |
| [检查改动](docs/Reference/reading.md) | `/diff` | 文件列表中按 `s` 切换是否仅显示已暂存的文件。 |
| [审批工具请求](docs/Reference/keyboard.md#工具审批) | 审批卡获得焦点后按 `Ctrl+F` | 有参数预览时展开或收起。按 `1` 立即允许一次，按 `2` 立即拒绝。 |
| [选择模型](docs/Reference/settings.md) | `/model` | 授权后，选择器列出可用的供应商和模型。 |
| [查看待发消息](docs/Reference/queue.md) | `/queue` | 显示队列或空队列提示。 |

## 支持环境

- 目前仅支持 Apple Silicon Mac（`darwin arm64`）。暂不提供 Intel Mac、Linux 或 Windows 的原生模块。
- 使用原生 arm64 版 Node.js `24.22.3`、DSH `0.3.0-rc.5` 和 pnpm `12.21.0`。
- 只在交互终端中使用。标准输出不是 TTY 时，插件会让 DSH 以状态码 `1` 退出。**请勿装入 Web 或后台服务使用的 profile。**

## 通过 npm 安装并启动

公开试用版 [`@dsh-build/tui@0.1.0-alpha.0`](https://www.npmjs.com/package/@dsh-build/tui) 已发布到 npm。GitHub 暂无 Release 或 Tag，请按 npm 上的精确版本安装。

### 安装 DSH 和 pnpm

先检查 Node.js，第一条命令应输出 `darwin arm64 v24.22.3`。如果已安装 DSH 和 pnpm，再运行后两条命令核对版本。

```sh
node -p "[process.platform, process.arch, process.version].join(' ')"
dsh --version
pnpm --version
```

如果 DSH 和 pnpm 的版本都符合要求，直接[安装插件并启动](#安装插件并启动)。还没安装时，在终端运行以下命令。

```sh
npm install --global @deepseek-ai/dsh@0.3.0-rc.5 pnpm@12.21.0
```

npm 12 默认拦截未经允许的安装脚本。即使 `pnpm --version` 能显示版本，DSH 调用 pnpm 时也可能报 `spawn ENOEXEC`。遇到这个错误，运行以下命令后重试安装插件。

```sh
npm rebuild --global --allow-scripts=pnpm pnpm
```

如果安装时加了 `--prefix <目录>`，把下面命令里的 `<目录>` 换成同一个路径，改用 `npm rebuild --global --prefix "<目录>" --allow-scripts=pnpm pnpm`。

### 安装插件并启动

在可信的项目目录中打开终端。首次安装时，给插件选一个未使用的独立配置名（profile）。下文以 `dshbuild` 为例，用其他名称时请一并替换。

```sh
dsh plugin --profile dshbuild add --save-exact @dsh-build/tui@0.1.0-alpha.0
dsh dshbuild
```

以后在同一个 `DSH_HOME` 下运行 `dsh dshbuild` 即可启动。

### 确认插件已加载

无需登录。在聊天输入框中输入 `/display` 并按 `Enter`。看到**消息显示**（**Message display**）面板就说明插件已加载。按 `Esc` 返回，输入 `/quit` 退出。

### 首次对话（可选）

用 [`/login`](docs/Reference/accounts.md) 授权模型供应商。只在掩码输入框中填写密钥。输入 `/model` 选择模型，核对工作目录、工具权限和计费后再发消息。

## 升级与卸载

先退出 DSH。升级时，将[安装命令](#安装插件并启动)中的 `0.1.0-alpha.0` 换成目标版本，保留原 profile 名和 `--save-exact`，再运行这条命令。

以下命令只卸载插件，保留数据目录。

```sh
dsh plugin --profile dshbuild remove @dsh-build/tui
```

## 安全与隐私

- 应用内拖选或双击选词默认自动复制。远程连接或本机复制不可用时，插件可能通过 OSC 52 请求终端写入剪贴板，不会通过该协议读取剪贴板。
- 要关闭自动复制，打开 `/display`，在**环境**中关闭**选中后自动复制**并保存。英文界面对应 **Terminal** 下的 **Copy on select**。
- 发送消息可能把内容传给模型服务并产生费用。
- `DSH_HOME` 只隔离配置和数据。工具仍能按你的权限读写项目文件和执行命令。详见[安全说明](SECURITY.md)。

## 文档与开发

![宿主从会话日志恢复数据，Cordis 插件通过 Node-API 与 Rust 界面交换事件和操作，终端处理 OSC 52 写入请求](docs/assets/architecture.svg)

图示对应当前固定的 DSH `0.3.0-rc.5`，展示组件关系和数据流。

- [操作索引](docs/README.md)收录[输入与附件](docs/Reference/input.md)、[计划与任务](docs/Reference/tasks.md)和[用户终端](docs/Reference/terminal.md)。
- [架构](docs/architecture.md)解释会话恢复和终端交互。[来源与许可](docs/Reference/01-source-ledger.md)列出固定版本。
- [开发指南](docs/development.md)介绍源码编译、本地打包和 `.tgz` 试装。
- [参与开发](CONTRIBUTING.md) · [变更记录](CHANGELOG.md) · [安全说明](SECURITY.md) · [Apache-2.0 许可证](LICENSE)
