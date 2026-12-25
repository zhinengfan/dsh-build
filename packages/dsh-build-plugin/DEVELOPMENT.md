# 开发 @dsh-build/plugin

Cordis 在 DSH 进程内加载此插件。插件从会话日志（Session Log）和宿主事件生成展示数据，通过 Node-API 交给 Rust。Rust 将按键和鼠标动作交回插件，由插件调用宿主服务。

- 代码分工与会话生命周期见[架构](../../docs/architecture.md)。
- 用户操作和快捷键见[产品行为](../../docs/README.md)。
- Agent 预设声明见 [agent-presets.patch.yml](agent-presets.patch.yml)。

## 构建与启动

在 Apple Silicon Mac 上[准备工具链](../../docs/start.md#先准备环境)。构建可能联网安装依赖，还会更新 Git 跟踪的 `lib/`。先保存需要保留的改动。打包需要 `lipo`、`codesign`、Cargo、rustc 和工具链随附的 Rust 标准库版权清单。

在仓库内构建，让 Cargo 读取 `.cargo/config.toml`。若设置了 `RUSTC_WRAPPER`，须确保仍执行 `scripts/remap-rustc.sh`。切换构建环境后请用新的构建目录，避免复用带本机路径的旧依赖。

[编译与打包](../../README.md#编译与打包)列出完整命令。`pnpm pack` 调用[打包脚本](scripts/pack-notices.py)检查架构和签名，并准备[许可声明](../../docs/Reference/01-source-ledger.md#依赖和许可证)。

单独开发插件时，在本目录运行 `../../scripts/host/run pnpm install --frozen-lockfile` 和 `../../scripts/host/run pnpm link:host`。之后用同一 pnpm 入口运行 `typecheck`、`test` 和 `build`。可选 peer 链接到本工作树 DSH 加载的同一模块实例。版本以[依赖声明](package.json)和[来源台账](../../docs/Reference/01-source-ledger.md)为准。`pnpm-workspace.yaml` 关闭 peer 自动安装，避免引入第二份宿主包。

## Node-API 边界

[src/types.ts](src/types.ts) 定义 `PresentationEvent`、`TuiAction` 和 `NativeBinding`。加载器要求 `startTui`、`pushEvents` 和 `dispose` 三个函数，诊断可用时还提供 `debugStats`。

插件启动时从 `native/` 加载编译产物。文件名、查找顺序和无法加载时的行为见 [native/README.md](native/README.md)。完整配置由 [src/index.ts](src/index.ts) 的 `Config` 定义。

## Node-API 测试

`pnpm test` 单独编译启用 `napi-tests` 的测试绑定，放在 `.test-dist/`。打包使用默认功能构建的 release 绑定。
