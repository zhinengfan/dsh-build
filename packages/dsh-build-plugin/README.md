# @dsh-build/tui

为 DeepSeek Harness（DSH）提供交互式终端界面。仅用于独立的终端 profile。请勿装入 Web 或后台服务使用的 profile，标准输出重定向时插件会退出宿主。

## 支持环境

**npm 已发布的 `0.1.0-alpha.0` 仅含 Apple Silicon Mac 模块。** 当前源码对应的 `0.2.0-alpha.0` 尚未发布到 npm。完整候选包支持以下目标。

| 运行环境 | 原生模块 |
|---|---|
| Apple Silicon Mac | `darwin-arm64` |
| Intel Mac | `darwin-x64` |
| Linux x64（Debian、Ubuntu、Arch Linux、Omarchy），glibc ≥ 2.36 | `linux-x64-gnu` |
| Linux arm64，glibc ≥ 2.36 | `linux-arm64-gnu` |

Windows 用户请使用 WSL + Windows Terminal。在 WSL 内安装并运行 Linux 版 Node.js 和 DSH，按架构使用 `linux-*-gnu` 模块。暂不支持原生 PowerShell、cmd 或使用 musl 的 Linux（如 Alpine）。

## 安装和启动

在可信项目目录的交互终端中检查环境。需要与目标架构一致的 Node.js `24.22.3`、DSH `0.3.0-rc.5` 和 pnpm `12.21.0`。

```sh
node -p "[process.platform, process.arch, process.version].join(' ')"
dsh --version
pnpm --version
```

在 Linux 或 WSL 中运行 `node -p "process.report.getReport().header.glibcVersionRuntime"`，确认 Node.js 检测到的 glibc 版本至少为 `2.36`。

npm 12 默认拦截未经允许的安装脚本。即使 `pnpm --version` 能显示版本，DSH 添加插件时也可能报 `spawn ENOEXEC`。遇到这个错误，运行以下命令后重试。

```sh
npm rebuild --global --allow-scripts=pnpm pnpm
```

如果安装时加了 `--prefix <目录>`，把 `<目录>` 换成同一个路径，改用 `npm rebuild --global --prefix "<目录>" --allow-scripts=pnpm pnpm`。

如果要沿用装过旧版的 profile，请先运行 `dsh plugin --profile demo remove @dsh-build/plugin`，再安装 `@dsh-build/tui`，避免重复注册。将 `demo` 换成实际的 profile 名称。

首次安装时，选择一个未使用的 profile 名称（以下用 `demo`）。仅当 Node.js 的平台、架构和版本为 `darwin arm64 v24.22.3` 时，才可从 npm 安装 [`@dsh-build/tui@0.1.0-alpha.0`](https://www.npmjs.com/package/@dsh-build/tui)。

```sh
dsh plugin --profile demo add --save-exact @dsh-build/tui@0.1.0-alpha.0
dsh --profile demo
```

Intel Mac 和 Linux 需使用包含对应模块的可信候选包。在包所在目录运行 `dsh plugin --profile demo add "file:$PWD/<包文件名>"`，将 `<包文件名>` 换成含 `.tgz` 后缀的完整文件名。回到项目目录运行 `dsh --profile demo`。

输入 `/display` 打开“消息显示”，按 Esc 返回，输入 `/quit` 退出。真实模型请求可能产生费用。再次启动时使用相同的 `DSH_HOME` 和 `dsh --profile demo`。

退出后可用 `dsh plugin --profile demo remove @dsh-build/tui` 卸载插件。Intel Mac 和 Linux 首次试装没有旧版可回退，卸载插件或恢复原来的隔离 profile 即可。

## Linux 剪贴板

默认用终端粘贴文本。应用直接收到 `Ctrl+V` 时不会读取剪贴板中的文本或图片。本机复制依次尝试 `wl-copy`、`xclip`。在 SSH 或 tmux 中，或本机复制不可用时，插件通过 OSC 52 请求终端写入剪贴板。**已发送至终端**只表示请求已发出。

## 许可

项目许可证和版权声明在包根目录的 `LICENSE` 和 `NOTICE`。第三方许可见 `lib/THIRD_PARTY_LICENSES.txt`、`native/CARGO_LICENSES.txt` 和 `native/COPYRIGHT-library.html`。
