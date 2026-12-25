# dsh-build 文档

dsh-build 是 DeepSeek Harness（DSH）的终端界面。在 Apple Silicon Mac 上[准备构建环境](start.md)。

已有本地安装包时，按[独立 profile 试装说明](../packages/dsh-build-plugin/README.md)操作。要自己打包，见[插件开发](../packages/dsh-build-plugin/DEVELOPMENT.md#构建与启动)。

## 处理手边的问题

| 你想做什么 | 直接查看 |
|---|---|
| 判断按键会作用在哪里 | [快捷键与焦点](Reference/keyboard.md) · [审批与提问](Reference/keyboard.md#审批与提问) |
| 找回旧对话或切换会话 | [用 `/resume` 查找和切换](Reference/sessions.md#查找和切换会话) |
| 回复失败后处理暂停队列 | [继续发送或清空未发项](Reference/queue.md#错误后继续发送) |
| 保存设置，确认其他窗口何时生效 | [会话、项目和用户默认值](Reference/settings.md#保存范围与生效时间) |
| 构建或启动失败 | [构建环境](start.md) |
| 升级宿主 | [当前基线 0.3.0-rc.4](Reference/01-source-ledger.md) · [历史迁移与数据保护（0.3.0-rc.1）](dsh-030-upgrade.md) · [复验下一版](guides/upgrade-host.md) |

## 理解实现

- [架构与设计取舍](architecture.md)说明为何[在同一进程接入](architecture.md#保持进程内接入)、[从会话日志恢复](architecture.md#从同一日志恢复)，以及[哪些交互可以共用](architecture.md#共享交互保留各自行为)。
- [会话缓存](design/session-cache.md)解释何时可以复用历史。
- [来源台账](Reference/01-source-ledger.md)列出固定版本、上游提交和第三方许可。

## 追溯历史

[版本记录](../CHANGELOG.md)列出历次变化。
