# @dsh-build/tui

为 DeepSeek Harness（DSH）提供交互式终端界面。仅用于独立的终端 profile。请勿装入 Web 或后台服务使用的 profile，标准输出重定向时插件会退出宿主。

## 支持环境

npm 包 [`@dsh-build/tui@0.2.0-alpha.0`](https://www.npmjs.com/package/@dsh-build/tui) 包含以下四个原生模块。插件根据 Node.js 的平台和架构自动选择对应模块。

| 运行环境 | 原生模块 |
|---|---|
| Apple Silicon Mac | `darwin-arm64` |
| Intel Mac | `darwin-x64` |
| Linux x64（Debian、Ubuntu、Arch Linux、Omarchy），glibc ≥ 2.36 | `linux-x64-gnu` |
| Linux arm64，glibc ≥ 2.36 | `linux-arm64-gnu` |

Windows x64 用户请使用 WSL + Windows Terminal。在 WSL 内安装并运行 Linux 版 Node.js 和 DSH，沿用上表的 Linux 模块和 glibc 要求。暂不支持原生 PowerShell、cmd、Windows ARM 或使用 musl 的 Linux（如 Alpine）。

## 安装和启动

在可信项目目录的交互终端中检查环境。需要与目标架构一致的 Node.js `24.22.3`、DSH `0.4.0-rc.2` 和 pnpm `12.21.0`。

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

本分支需要 DSH `0.4.0-rc.2`。已发布的插件和本地候选包可能使用不同的宿主。通过 npm 安装前，请用下方的 `npm view` 命令检查 `peerDependencies`，确认 `@deepseek-ai/dsh` 精确匹配该版本。如果使用本地候选包，请先核对摘要，再将下方 `dsh plugin` 命令中的包名和版本换成 `.tgz` 的绝对路径。

首次安装时，选择一个未使用的 profile 名称（以下用 `demo`）。升级 `@dsh-build/tui` 时，先退出 DSH，再用原 profile 名运行下方的安装命令。

如果原 profile 装的是旧包 `@dsh-build/plugin`，请先运行 `dsh plugin --profile demo remove @dsh-build/plugin`，避免重复注册。将 `demo` 换成实际的 profile 名称。

```sh
# 把 <插件版本> 换成要安装的准确版本。核对输出后再安装。
npm view "@dsh-build/tui@<插件版本>" peerDependencies --json
dsh plugin --profile demo add --save-exact "@dsh-build/tui@<插件版本>"
dsh --profile demo
```

输入 `/display` 打开“消息显示”，按 Esc 返回，输入 `/quit` 退出。真实模型请求可能产生费用。再次启动时使用相同的 `DSH_HOME` 和 `dsh --profile demo`。

退出后可用 `dsh plugin --profile demo remove @dsh-build/tui` 卸载插件。Intel Mac 和 Linux 首次试装没有旧版可回退，卸载插件或恢复原来的隔离 profile 即可。

## 文件权限

在 POSIX 系统上，DSH 的 `write` 和 `apply_patch` 新建文本文件时遵循启动进程的 `umask`。常见的 `022` 会生成 `0644`，同机其他用户可能有权读取。需要私有文件时，在启动前运行 `umask 077`，或使用只有本人能进入的目录。TUI 不修改进程的掩码，也不批量更改已有文件的权限。

## Linux 剪贴板

默认用终端粘贴文本。应用直接收到 `Ctrl+V` 时不会读取剪贴板中的文本或图片。本机复制依次尝试 `wl-copy`、`xclip`。在 SSH 或 tmux 中，或本机复制不可用时，插件通过 OSC 52 请求终端写入剪贴板。**已发送至终端**只表示请求已发出。

## 许可

项目许可证和版权声明在包根目录的 `LICENSE` 和 `NOTICE`。第三方许可见 `lib/THIRD_PARTY_LICENSES.txt`、`native/CARGO_LICENSES.txt` 和 `native/COPYRIGHT-library.html`。
