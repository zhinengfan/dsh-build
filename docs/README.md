# dsh-build 文档

首次使用时，按[源码安装教程](../README.md#编译与打包)打包并试装。输入 `/display` 打开**消息显示**面板，确认插件已加载。英文界面的面板标题为 **Message display**。按 `Esc` 关闭面板，输入 `/quit` 退出。已有安装包时，直接[在独立配置中试装](../packages/dsh-build-plugin/README.md)。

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

- [变更记录](../CHANGELOG.md)列出项目改动。
- [架构](architecture.md)说明插件如何对接宿主和恢复历史。
- [来源与许可](Reference/01-source-ledger.md)列出依赖版本、上游提交和许可文件。
- [参与开发](../CONTRIBUTING.md)列出构建检查和[宿主升级步骤](../CONTRIBUTING.md#升级-dsh-宿主)。
- [DSH 0.3.0-rc.1 备份与恢复](dsh-030-upgrade.md)仅适用于该次历史迁移。
