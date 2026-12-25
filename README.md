# dsh-build

dsh-build 是为 DeepSeek Harness（DSH）独立维护的终端界面插件。你可以在终端里对话、查看工具改动、审批命令和恢复会话。本项目非官方，与 DeepSeek、xAI 均无官方关联。

仅支持 **macOS Apple Silicon** 和交互终端。需要 Git、macOS 命令行开发工具、mise、Node.js `24.22.3`、Python 3.11 或更新版本、支持 Rust 2024 的工具链及标准库文档。宿主固定为 DSH `0.3.0-rc.4`。构建会联网安装锁定依赖，并更新仓内 `lib/`。

## 编译与打包

在仓库根目录执行。首次使用请先用 `mise install node@24.22.3` 准备 Node。

```sh
(
  set -e
  mkdir -p .artifacts/release
  cd packages/dsh-build-plugin
  ../../scripts/host/run pnpm install --frozen-lockfile
  ../../scripts/host/run pnpm link:host
  ../../scripts/host/run pnpm build
  (cd ../../crates/dsh-build-tui && cargo build --release --locked)
  cp ../../crates/dsh-build-tui/target/release/libdsh_build_tui.dylib native/dsh_build_tui.darwin-arm64.node
  codesign -f -s - native/dsh_build_tui.darwin-arm64.node
  ../../scripts/host/run pnpm pack --pack-destination ../../.artifacts/release
)
```

## 安装与卸载

在仓库根目录用项目锁定的宿主安装。以下示例使用独立数据目录，重开或卸载时请使用同一目录。

```sh
export DSH_HOME="$PWD/.artifacts/demo-home"
scripts/host/run dsh plugin --profile demo add "file:$PWD/.artifacts/release/dsh-build-plugin-0.0.1.tgz"
scripts/host/run dsh --profile demo
```

退出后，在同一终端卸载插件。保留会话和设置前请勿删除数据目录。

```sh
DSH_HOME="$PWD/.artifacts/demo-home" scripts/host/run dsh plugin --profile demo remove @dsh-build/plugin
```

## 复制与隐私

应用内拖选或双击选词默认自动复制。要关闭，在 `/display` 的「环境」中关闭「选中后自动复制」，选择保存范围。关闭后仍可手动复制。在远程终端或本机复制不可用时，插件可能用 OSC 52 请求终端写入剪贴板，不用它读取剪贴板。终端是否接受由终端设置决定。

发送消息可能向模型服务传输内容并产生费用。工具可以访问本地文件和执行命令，独立数据目录不限制这些权限。请先核对模型、目录和审批范围。详见[安全说明](SECURITY.md)、[操作指南](docs/README.md)和[来源与许可](docs/Reference/01-source-ledger.md)。
