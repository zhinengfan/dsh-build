# 开发 @dsh-build/tui

Cordis 在 DSH 进程内加载此插件。插件从会话日志（Session Log）和宿主事件生成展示数据，通过 Node-API 交给 Rust。Rust 将按键和鼠标动作交回插件，由插件调用宿主服务。

- 代码分工与会话生命周期见[架构](../../docs/architecture.md)。
- 用户操作和快捷键见[产品行为](../../docs/README.md)。
- Agent 预设声明见 [agent-presets.patch.yml](agent-presets.patch.yml)。

## 构建与启动

在[支持的目标平台](README.md#支持环境)上按[编译与打包](../../docs/development.md#编译与打包)准备工具链，按[构建本机模块](../../docs/development.md#构建本机模块)安装依赖、链接宿主、运行测试并构建本机原生模块。构建会更新 Git 跟踪的 `lib/`，先保存需要保留的改动。依赖版本以[依赖声明](package.json)和[来源台账](../../docs/Reference/01-source-ledger.md)为准；完整合包流程见 [CI 合包](../../docs/development.md#ci-合包)。

## Node-API 边界

[src/types.ts](src/types.ts) 定义 `PresentationEvent`、`TuiAction` 和 `NativeBinding`。加载器要求 `startTui`、`pushEvents` 和 `dispose` 三个函数，诊断可用时还提供 `debugStats`。

插件启动时从 `native/` 加载编译产物。目标选择和错误码见 [native/README.md](native/README.md)。完整配置由 [src/index.ts](src/index.ts) 的 `Config` 定义。

## Node-API 测试

`pnpm test` 单独编译启用 `napi-tests` 的测试绑定，放在 `.test-dist/`。打包使用默认功能构建的 release 绑定。
