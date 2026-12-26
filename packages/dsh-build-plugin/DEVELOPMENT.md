# 开发 @dsh-build/tui

Cordis 在 DSH 进程内加载此插件。插件从会话日志（Session Log）和宿主事件生成展示数据，通过 Node-API 交给 Rust。Rust 将按键和鼠标动作交回插件，由插件调用宿主服务。

- 代码分工与会话生命周期见[架构](../../docs/architecture.md)。
- 用户操作和快捷键见[产品行为](../../docs/README.md)。
- Agent 预设声明见 [agent-presets.patch.yml](agent-presets.patch.yml)。

## 构建与启动

在[支持的目标平台](README.md#支持环境)上[准备工具链](../../docs/development.md#编译与打包)。构建会更新 Git 跟踪的 `lib/`。先保存需要保留的改动。

在仓库内构建，让 Cargo 读取 `.cargo/config.toml`。若设置了 `RUSTC_WRAPPER`，须确保仍执行 `scripts/remap-rustc.sh`。切换构建环境后用新的构建目录，避免复用带本机路径的旧依赖。

单独开发插件时，在本目录运行 `../../scripts/host/run pnpm install --frozen-lockfile` 和 `../../scripts/host/run pnpm link:host`。之后用同一 pnpm 入口运行 `typecheck`、`test` 和 `build`。可选 peer 链接到本工作树 DSH 加载的同一模块实例。版本以[依赖声明](package.json)和[来源台账](../../docs/Reference/01-source-ledger.md)为准。`pnpm-workspace.yaml` 关闭 peer 自动安装，避免引入第二份宿主包。

[原生构建脚本](scripts/build-native.sh)每次只构建本机目标。`pnpm test` 调用 `scripts/build-native.sh debug`。要构建本机 release 模块，运行 `../../scripts/host/run scripts/build-native.sh release`。脚本在 macOS 上自动签名。

完整包由 [CI 合包](../../docs/development.md#ci-合包)任务生成。它汇集四份模块，通过 `DSH_NATIVE_GRAPHS` 把对应的依赖图目录交给 [prepack 脚本](scripts/pack-notices.py)，只运行一次 `pnpm pack`。单机产物不足以打包。

## Node-API 边界

[src/types.ts](src/types.ts) 定义 `PresentationEvent`、`TuiAction` 和 `NativeBinding`。加载器要求 `startTui`、`pushEvents` 和 `dispose` 三个函数，诊断可用时还提供 `debugStats`。

插件启动时从 `native/` 加载编译产物。目标选择和错误码见 [native/README.md](native/README.md)。完整配置由 [src/index.ts](src/index.ts) 的 `Config` 定义。

## Node-API 测试

`pnpm test` 单独编译启用 `napi-tests` 的测试绑定，放在 `.test-dist/`。打包使用默认功能构建的 release 绑定。
