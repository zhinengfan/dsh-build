# 从源码构建和试装 dsh-build

日常使用请按[首页说明](../README.md)从 npm 安装。本页介绍如何从源码构建、打包和试装插件，供二次开发使用。

## 编译与打包

在 Apple Silicon Mac 上准备 Git、Xcode 命令行工具、`lipo`、`codesign`、`mise` 和 Python。准备支持 Rust 2024 的 Cargo 和 `rustc`。打包时，`mise exec` 使用的 Rust 工具链必须包含 `share/doc/rust/COPYRIGHT-library.html`。

运行[仓库检查脚本](../CONTRIBUTING.md)需要 Python `3.11+`，可用 `mise` 安装的 `3.12.13`。

在 Bash 或 zsh 中克隆仓库。后续命令都从仓库根目录开始。

```sh
git clone https://github.com/zhinengfan/dsh-build.git && cd dsh-build
```

构建会联网安装锁定的依赖，并更新 Git 跟踪的 `packages/dsh-build-plugin/lib/`。宿主脚本会准备 DSH 和 pnpm `12.21.0`。先确认版本输出为 `0.3.0-rc.5`，不符时停止。

```sh
(
	set -euo pipefail
	mise install node@24.22.3
	scripts/host/run dsh --version
)
```

编译插件并签名。最后一行会打印生成的包路径。

```sh
(
	set -euo pipefail
	mkdir -p .artifacts/release
	cd packages/dsh-build-plugin
	../../scripts/host/run pnpm install --frozen-lockfile
	../../scripts/host/run pnpm link:host
	../../scripts/host/run pnpm build
	(cd ../../crates/dsh-build-tui && cargo build --release --locked)
	cp ../../crates/dsh-build-tui/target/release/libdsh_build_tui.dylib native/dsh_build_tui.darwin-arm64.node
	codesign -f -s - native/dsh_build_tui.darwin-arm64.node
	../../scripts/host/run pnpm pack --pack-destination ../../.artifacts/release
	cd ../..
	test -f .artifacts/release/dsh-build-tui-0.1.0-alpha.0.tgz
	printf '%s\n' "$PWD/.artifacts/release/dsh-build-tui-0.1.0-alpha.0.tgz"
)
```

## 安装与卸载

在交互终端中用独立的 `DSH_HOME` 试装本地 `.tgz`。启动前先看[安全说明](../SECURITY.md)。

- 应用内拖选或双击选词默认自动复制。远程连接或本机复制不可用时，插件可能通过 OSC 52 请求终端写入剪贴板。插件不用该协议读取剪贴板。要关闭自动复制，在 `/display` 的**环境**中关闭**选中后自动复制**并保存。英文界面中，该选项是 **Terminal** 下的 **Copy on select**。
- 发送消息可能把内容传给模型服务并产生费用。首次检查只用 `/display` 打开**消息显示**面板，无需登录。
- `DSH_HOME` 隔离配置和数据。工具仍能按你的权限读写文件和执行命令。不要在仓库根目录试跑有写入权限的任务。

### 首次安装

`dsh plugin add` 可能需要联网从包注册表下载依赖。

整段运行并记下打印的 `DSH_HOME`。每次执行都会创建新目录。安装失败时子 Shell 会停止，退出后当前终端的配置不变。

```sh
(
	set -euo pipefail
	test -f .artifacts/release/dsh-build-tui-0.1.0-alpha.0.tgz
	DSH_HOME=$(mktemp -d)
	test -n "$DSH_HOME" && test -d "$DSH_HOME" || exit 1
	export DSH_HOME
	printf 'DSH_HOME=%s\n' "$DSH_HOME"
	scripts/host/run dsh plugin --profile demo add "file:$PWD/.artifacts/release/dsh-build-tui-0.1.0-alpha.0.tgz"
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
