# dsh-build

**Native Rust TUI for DeepSeek Harness.**

![dsh-build 的原生 Rust 终端界面，可在 DeepSeek Harness 中恢复会话、检查改动和审批命令](docs/assets/hero.svg)

dsh-build 为 DeepSeek Harness（DSH）提供轻量、简洁的终端界面。这款非官方插件独立维护，与 DeepSeek、xAI 和 Orca 均无官方关联。

[快速开始](#通过-npm-安装并启动) · [操作索引](docs/README.md) · [架构](docs/architecture.md)

**原生 Rust 渲染。** TypeScript（Cordis）和 Rust（Ratatui）在同一个 DSH 进程内通过 Node-API 直连，不经 HTTP 或 JSON-RPC。Rust 处理输入和绘制，打字、滚动都跟手。

**只做 DSH 的终端界面。** 打开就是对话和输入框。写代码时，审批请求单独显示，命令和补丁按需展开。

**一份 Session Log，四种显示方式。** dsh-build 与 DSH 共用会话日志，把日志事件直接映射到时间线。权限和持久化由 DSH 管理，插件不另建历史库。用 [`/display`](docs/Reference/settings.md#显示内容) 调整全屏时间线的[显示密度和可见项](docs/Reference/reading.md#工具和回合结果)。

- **默认**把连续的常规操作折成一行，例如 `读取 × 6 · 执行 × 4 · 浏览 × 1`。出错时单独显示原因。
- **详细**对齐操作目标和结果，展开可看单次调用和补丁。
- **调试**按实际的 `step/start` 和 `step/end` 逐次还原调用链，展开可查调用标识、参数和返回值。
- **自定义**可逐项勾选要显示的内容。

**原生适配 Orca。** 在本机 Orca 工作区，从 [`/diff`](docs/Reference/reading.md#在-orca-中打开文件) 或回合末尾的**工具记录**、**工作区变更**、**交付文件**中选中文件。按 `Enter` 打开并聚焦 Git Diff，按 `o` 打开并聚焦原文件。在已确认的非 Git 工作区，两个键都打开并聚焦原文件。把 [Orca 截图路径](docs/Reference/input.md#终端粘贴的是图片路径)单独粘贴到聊天框，可将截图转为图片附件发送。

在时间线里拖选一段回复，按 `Alt+R` 就能引用到草稿。

## 通过 npm 安装并启动

### 支持环境

npm 包 [`@dsh-build/tui@0.2.0-alpha.0`](https://www.npmjs.com/package/@dsh-build/tui) 包含以下四个原生模块。插件根据 Node.js 的平台和架构自动选择对应模块。

| 运行环境 | 原生模块 |
|---|---|
| Apple Silicon Mac | `darwin-arm64` |
| Intel Mac | `darwin-x64` |
| Linux x64（Debian、Ubuntu、Arch Linux、Omarchy），glibc ≥ 2.36 | `linux-x64-gnu` |
| Linux arm64，glibc ≥ 2.36 | `linux-arm64-gnu` |

Windows x64 用户请使用 WSL + Windows Terminal。在 WSL 内安装并运行 Linux 版 Node.js 和 DSH，沿用上表的 Linux 模块和 glibc 要求。暂不支持原生 PowerShell、cmd、Windows ARM 或使用 musl 的 Linux（如 Alpine）。

在 Linux 或 WSL 中运行 `node -p "process.report.getReport().header.glibcVersionRuntime"`，确认 Node.js 检测到的 glibc 版本至少为 `2.36`。

使用与目标架构一致的 Node.js `24.22.3`、DSH `0.4.0-rc.2` 和 pnpm `12.21.0`。

仅用于交互终端。**请勿装入 Web 或后台服务使用的 profile。** 标准输出不是 TTY 时，插件会让 DSH 以状态码 `1` 退出。

### 安装 DSH 和 pnpm

先检查 Node.js。输出的前两项应为 `darwin arm64`、`darwin x64`、`linux x64` 或 `linux arm64`，第三项应为 `v24.22.3`。

```sh
node -p "[process.platform, process.arch, process.version].join(' ')"
```

已安装 DSH 和 pnpm 的话，用 `dsh --version` 和 `pnpm --version` 核对版本。版本匹配可直接[安装插件并启动](#安装插件并启动)。需要安装指定版本时，运行以下命令。

```sh
npm install --global @deepseek-ai/dsh@0.4.0-rc.2 pnpm@12.21.0
```

### 安装插件并启动

本分支需要 DSH `0.4.0-rc.2`。已发布的插件和本地候选包可能使用不同的宿主。通过 npm 安装前，请用下方的 `npm view` 命令检查 `peerDependencies`，确认 `@deepseek-ai/dsh` 精确匹配该版本。如果 npm 上还没有匹配版本，请按[试装步骤](docs/development.md#安装与卸载)安装对应的候选包。

在可信的项目目录中打开终端。示例使用独立的配置名（profile）`dshbuild`。如果这个名称已被占用，把下文的 `dshbuild` 都换成新名称。

```sh
# 把 <插件版本> 换成要安装的准确版本。核对输出后再安装。
npm view "@dsh-build/tui@<插件版本>" peerDependencies --json
dsh plugin --profile dshbuild add --save-exact "@dsh-build/tui@<插件版本>"
dsh dshbuild
```

以后在同一个 `DSH_HOME` 下运行 `dsh dshbuild` 即可启动。

<details>
<summary>安装插件时报 <code>spawn ENOEXEC</code></summary>

npm 12 默认拦截未经允许的安装脚本。即使 `pnpm --version` 能显示版本，DSH 也可能无法调用 pnpm。按上文全局安装时，运行以下命令。

```sh
npm rebuild --global --allow-scripts=pnpm pnpm
```

如果安装 pnpm 时用了 `--prefix`，改用下面的命令，把 `<目录>` 换成当时的安装目录。

```sh
npm rebuild --global --prefix "<目录>" --allow-scripts=pnpm pnpm
```

然后重新运行插件安装命令。

</details>

### 确认插件已加载

无需登录。在聊天框输入 `/display` 并按 `Enter`，看到**消息显示**（**Message display**）面板就说明插件已加载。

在**显示预设**一行按左右键切换默认、详细和调试。手动勾选显示项后，预设变为**自定义**。按 `Esc` 返回。要退出时输入 `/quit`。如果仍有草稿、待发消息或运行中的工作，界面会先提示可能丢失的内容。[查看退出和继续发送的按键](docs/Reference/keyboard.md#esc-关闭哪一层)。

### 首次对话（可选）

用 [`/login`](docs/Reference/accounts.md) 授权模型供应商。只在掩码输入框中填写密钥。用 [`/model`](docs/Reference/settings.md) 选择模型，核对工作目录、工具权限和计费后再发消息。

## 升级与卸载

先退出 DSH。升级时，用原 profile 名重新运行[安装命令](#安装插件并启动)，保留 `--save-exact`。要安装其他版本，先确认它包含当前平台的模块，再把 `<插件版本>` 换成确切的版本号，避免使用 `^0.2.0-alpha.0` 这样的版本范围。

Intel Mac 和 Linux 首次试装没有旧版可回退。要撤销试装，[从隔离 profile 卸载插件](docs/development.md#卸载)或恢复原来的隔离 profile。

卸载时使用原 profile 名。以下命令只移除插件，保留数据目录。

```sh
dsh plugin --profile dshbuild remove @dsh-build/tui
```

## 安全与隐私

在 POSIX 系统上，DSH 的 `write` 和 `apply_patch` 新建文本文件时遵循启动进程的 `umask`。常见的 `022` 会生成 `0644`，同机其他用户可能有权读取。需要私有文件时，在启动前运行 `umask 077`，或使用只有本人能进入的目录。TUI 不修改进程的掩码，也不批量更改已有文件的权限。

- Linux 默认用[终端粘贴文本](docs/Reference/input.md#粘贴文本)。应用直接收到 `Ctrl+V` 时不会读取剪贴板中的文本或图片。
- 应用内拖选或双击选词默认自动复制。要关闭，打开 `/display`，在**环境**中关闭**选中后自动复制**并保存。英文界面对应 **Terminal** 下的 **Copy on select**。
- Linux 本机复制时依次尝试 `wl-copy`、`xclip`。在 SSH 或 tmux 中，或本机复制不可用时，插件通过 [OSC 52](docs/Reference/reading.md#复制指定回合或选区) 请求终端写入剪贴板，不通过它读取剪贴板。
- 发送消息可能把内容传给模型服务并产生费用。
- `DSH_HOME` 只隔离配置和数据。工具仍能按你的权限读写项目文件、执行命令。详见[安全说明](SECURITY.md)。

## 文档与开发

- [操作索引](docs/README.md) · [输入与附件](docs/Reference/input.md) · [快捷键与审批](docs/Reference/keyboard.md#工具审批) · [提交队列](docs/Reference/queue.md)
- [会话与分支](docs/Reference/sessions.md) · [时间线与阅读器](docs/Reference/reading.md) · [计划与任务](docs/Reference/tasks.md) · [用户终端](docs/Reference/terminal.md)
- [架构](docs/architecture.md) · [开发指南](docs/development.md)（本机构建、CI 合包和 `.tgz` 试装） · [参与开发](CONTRIBUTING.md) · [变更记录](CHANGELOG.md)

![DSH 从会话日志恢复历史，Cordis 插件通过 Node-API 与 Rust 界面交换事件和操作，终端处理 OSC 52 写入请求](docs/assets/architecture.svg)

## 许可

dsh-build 采用 [Apache-2.0 许可证](LICENSE)。第三方组件及其许可见[来源与许可](docs/Reference/01-source-ledger.md)和[版权声明](NOTICE)。
