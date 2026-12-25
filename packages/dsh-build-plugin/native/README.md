# Rust 原生模块

构建和签名步骤见[插件开发说明](../DEVELOPMENT.md#构建与启动)。

编译产物命名为 `dsh_build_tui.<platform-arch>.node`，例如 `dsh_build_tui.darwin-arm64.node`。[加载器](../src/native.ts)只加载包内当前平台和架构对应的普通文件，拒绝符号链接和其他文件名。

加载器要求[绑定接口](../DEVELOPMENT.md#node-api-边界)中的三个核心函数。产物缺失、无法加载或缺少必要导出时，插件记录错误，TUI 不会启动。
