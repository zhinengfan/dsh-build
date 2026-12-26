# Rust 原生模块

[`package.json#files`](../package.json) 是决定随包分发哪些模块的唯一清单。文件名为 `native/dsh_build_tui.<key>.node`。构建和签名步骤见[插件开发说明](../DEVELOPMENT.md#构建与启动)。

[加载器](../src/native.ts)按 Node.js 的 `process.platform` 和 `process.arch` 选择唯一的目标键。macOS 使用 `darwin-arm64` 或 `darwin-x64`。Linux 使用 `linux-arm64-gnu` 或 `linux-x64-gnu`，并从 `process.report.getReport().header.glibcVersionRuntime` 确认运行时 glibc ≥ 2.36。

加载器只尝试清单中对应的路径，不搜索替代文件。加载失败时，插件向标准错误输出错误码、目标和重装提示，请求宿主以状态码 `1` 退出。

| 错误码 | 原因 |
|---|---|
| `E_NATIVE_UNSUPPORTED` | 不支持当前系统或 Node.js 架构。 |
| `E_NATIVE_LIBC` | glibc 版本过低、无法读取或格式不明。 |
| `E_NATIVE_NOT_SHIPPED` | 包清单未列出当前目标的模块。 |
| `E_NATIVE_MISSING` | 模块或目录缺失，或无法访问。 |
| `E_NATIVE_UNSAFE` | 加载器拒绝符号链接。`native/` 必须是目录，模块必须是普通文件。 |
| `E_NATIVE_DLOPEN` | 动态加载失败。检查架构，macOS 上还要检查签名。 |
| `E_NATIVE_EXPORTS` | 缺少[绑定接口](../DEVELOPMENT.md#node-api-边界)要求的 `startTui`、`pushEvents` 或 `dispose` 函数。 |
