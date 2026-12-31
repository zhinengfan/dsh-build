# dsh-build 文档

首次使用时，先核对[支持环境](../README.md#支持环境)。运行 `npm view "@dsh-build/tui@<插件版本>" peerDependencies --json`，确认 `@deepseek-ai/dsh` 精确匹配 `0.4.0-rc.2`，再[安装插件并启动](../README.md#安装插件并启动)。如果 npm 上还没有匹配版本，请按[试装步骤](development.md#安装与卸载)安装对应的候选包。输入 `/display` 打开**消息显示**（**Message display**）面板，确认插件已加载。按 `Esc` 返回，输入 `/quit` 退出。

## 日常操作

| 需要查什么 | 参考页 |
|---|---|
| 登录供应商、登出、核对用量 | [账号与用量](Reference/accounts.md) |
| 切换模型、调整权限、保存显示选项 | [模型与设置](Reference/settings.md) |
| 换行、补全、粘贴图片 | [输入与附件](Reference/input.md) |
| 切换焦点、审批、退出 | [快捷键与焦点](Reference/keyboard.md) |
| 排队、插话、修改待发消息 | [提交队列](Reference/queue.md) |
| 查看工具结果、复制回复、检查文件改动 | [时间线与阅读器](Reference/reading.md) |
| 恢复会话、回退、创建分支 | [会话与分支](Reference/sessions.md) |
| 查看目标、待办和团队进度 | [计划与任务](Reference/tasks.md) |
| 执行单条命令、保留终端环境 | [Shell 与用户终端](Reference/terminal.md) |

## 开发与维护

- [开发指南](development.md)介绍本机构建、CI 合包和 `.tgz` 试装。
- [变更记录](../CHANGELOG.md)列出项目改动。
- [架构](architecture.md)说明插件如何对接宿主和恢复历史。
- [来源与许可](Reference/01-source-ledger.md)列出依赖版本、上游提交和许可文件。
- [参与开发](../CONTRIBUTING.md)列出构建检查和提交要求。
- [宿主升级手册](host-upgrade.md)说明升级 DSH 宿主时的版本锁定、隔离启动、会话数据保护和跨会话回归验证。
