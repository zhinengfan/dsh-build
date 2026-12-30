# 从源码构建和试装 dsh-build

在[支持的平台](../README.md#支持环境)上，可直接[通过 npm 安装并启动](../README.md#通过-npm-安装并启动)。开发时可构建本机模块。试装完整候选包请使用 CI 生成的 `.tgz`。

## 编译与打包

准备 Git、`mise`、Cargo 和 `rustc`。CI 使用 Rust `1.100.1`。[仓库检查脚本](../CONTRIBUTING.md)需要 Python `3.11+`。Node.js 和 Rust 的目标架构须与本机一致。

- macOS 需要 Xcode 命令行工具，包括 `lipo`、`otool` 和 `codesign`。
- GNU Linux 需要 glibc ≥ 2.36、C 编译工具链和 binutils 提供的 `readelf`。

在 Bash 或 zsh 中克隆仓库。后续命令都从仓库根目录开始。

```sh
git clone https://github.com/zhinengfan/dsh-build.git && cd dsh-build
```

### 构建本机模块

构建会联网安装锁定的依赖，并更新 Git 跟踪的 `packages/dsh-build-plugin/lib/`。宿主脚本会准备 DSH 和 pnpm `12.21.0`。

```sh
(
	set -euo pipefail
	mise install node@24.22.3 python@3.12.13
	export PATH="$(mise where python@3.12.13)/bin:$PATH"
	test "$(scripts/host/run dsh --version)" = 0.4.0-rc.2
	cd packages/dsh-build-plugin
	../../scripts/host/run pnpm install --frozen-lockfile
	../../scripts/host/run pnpm link:host
	../../scripts/host/run pnpm typecheck
	../../scripts/host/run pnpm build
	../../scripts/host/run pnpm test
	../../scripts/host/run scripts/build-native.sh release
)
```

[构建脚本](../packages/dsh-build-plugin/scripts/build-native.sh)只构建本机目标。`pnpm test` 调用 `scripts/build-native.sh debug`，将测试模块写入 `.test-dist/tui.node`。`release` 将模块写入 `native/dsh_build_tui.<key>.node`，输出 SHA-256。macOS 上脚本还会签名、验证签名并输出 CDHash。

宿主用 npm 锁定 CLI 及服务。插件的 pnpm 锁只安装自身依赖和开发工具，`autoInstallPeers: false` 防止引入第二份宿主。若本地检查提示 peer 版本或路径不匹配，核对[宿主绑定](Reference/01-source-ledger.md#本机-host-绑定与运行基线)，再运行 `pnpm link:host`。

### CI 合包

不要用单机产物运行 `pnpm pack`。[npm package CI](../.github/workflows/npm-package-ci.yml) 由维护者手动触发。完整矩阵执行以下步骤。

1. CI 在各目标平台运行 `packages/dsh-build-plugin/scripts/build-native.sh release`。脚本把依赖图写入 `DSH_NATIVE_GRAPHS` 指定目录的 `<key>.json`。Linux 使用 glibc 2.36 的 Debian Bookworm 构建环境。
2. [合包脚本](../tools/package-manifest.py)核对提交、工具链和构建记录，按[插件清单](../packages/dsh-build-plugin/package.json)收集四份模块。它把 `DSH_NATIVE_GRAPHS` 指向汇总后的依赖图目录，只运行一次 `pnpm pack`。`prepack` 核对各目标的依赖图和模块摘要，合并[许可声明](Reference/01-source-ledger.md#依赖和许可证)。
3. 合包脚本用 `tools/repo-check.py --tgz` 和每个目标的 SHA-256 检查归档，生成 `manifest.json` 和 `SHA256SUMS`。四个目标分别在隔离 profile 中安装并启动同一份 `.tgz`。
4. [安装测试](../tools/test-installed-package.py)检查原生摘要和插件加载结果，在同一进程从宿主和已安装插件分别解析 25 个模块，用 `Object.is` 比较 36 个导出。测试还覆盖错版拒绝、正常退出、信号和断连，在独立子进程验证三种 `umask` 下的新建、替换和移动权限。

## 安装与卸载

只试装时，克隆仓库并在仓库根目录运行 `mise install node@24.22.3` 即可，无需编译本机模块。

将可信的 CI 产物 `dsh-build-tui` 解压到空目录 `.artifacts/release/`。在该目录运行 `shasum -a 256 -c SHA256SUMS`（macOS）或 `sha256sum -c SHA256SUMS`（Linux），确认 `.tgz` 和 `manifest.json` 的摘要匹配。回到仓库根目录，用独立的 `DSH_HOME` 试装。启动前先看[安全说明](../SECURITY.md)。

- 在 POSIX 系统上，DSH 0.4.0-rc.2 的 `write`、`apply_patch` 添加文件和 `writeText` 新建文本时遵循启动进程的 `umask`。`022`、`027`、`077` 分别生成 `0644`、`0640`、`0600`。同机其他用户可能读到前两种文件。需要私有文件时，在启动前运行 `umask 077`，或使用只有本人能进入的目录。TUI 不改掩码或批量调整已有文件权限。
- [安装回归测试](../tools/test-installed-file-modes.mjs)直接读取文件模式。三种掩码下，新建字节文件均为 `0600`，替换或移动 `0751` 文件后仍是 `0751`。插件复制临时文件和恢复预览缓存使用 `0600` 文件和 `0700` 目录。Git 差异通常只反映可执行位变化，核对全部权限请查看实际文件。
- 应用内拖选或双击选词默认自动复制。远程连接或本机复制不可用时，插件可能通过 OSC 52 请求终端写入剪贴板。插件不用该协议读取剪贴板。要关闭自动复制，在 `/display` 的**环境**中关闭**选中后自动复制**并保存。英文界面中，该选项是 **Terminal** 下的 **Copy on select**。
- 发送消息可能把内容传给模型服务并产生费用。首次检查只用 `/display` 打开**消息显示**面板，无需登录。
- `DSH_HOME` 隔离配置和数据。工具仍能按你的权限读写文件和执行命令。不要在仓库根目录试跑有写入权限的任务。

### 首次安装

`dsh plugin add` 可能需要联网从包注册表下载依赖。

整段运行并记下打印的 `DSH_HOME`。每次执行都会创建新目录。安装失败时子 Shell 会停止，退出后当前终端的配置不变。

```sh
(
	set -euo pipefail
	set -- "$PWD"/.artifacts/release/*.tgz
	test "$#" -eq 1
	test -f "$1"
	DSH_HOME=$(mktemp -d)
	test -n "$DSH_HOME" && test -d "$DSH_HOME" || exit 1
	export DSH_HOME
	printf 'DSH_HOME=%s\n' "$DSH_HOME"
	scripts/host/run dsh plugin --profile demo add "file:$1"
	scripts/host/run dsh --profile demo
)
```

在聊天输入框中输入 `/display` 并按 `Enter`。看到**消息显示**面板就说明插件已加载。英文界面的面板标题为 **Message display**。按 `Esc` 关闭面板。要结束试装，输入 `/quit` 退出。

### 可选的首次对话

新配置没有可用凭据时，`/model` 会提示**模型目录为空**，不会打开选择器。先用 [`/login`](Reference/accounts.md) 授权供应商。只在掩码输入框中填写密钥。授权后，输入 `/model` 查看可用模型。

核对工作目录、模型、计费和工具权限后，再发送一条不含私人信息的消息。

### 重开

临时目录可能被系统清理。把下面两段中的 `/上次的目录` 换成首次打印的绝对路径。若 `profiles/demo` 已不存在，停止操作。省略 `DSH_HOME` 会使用另一份配置。

```sh
(
	set -euo pipefail
	export DSH_HOME="/上次的目录"
	test -d "$DSH_HOME/profiles/demo"
	scripts/host/run dsh --profile demo
)
```

### 卸载

先退出界面。以下命令只移除插件。需要保留会话和设置时，另行备份数据目录。

```sh
(
	set -euo pipefail
	export DSH_HOME="/上次的目录"
	test -d "$DSH_HOME/profiles/demo"
	scripts/host/run dsh plugin --profile demo remove @dsh-build/tui
)
```
