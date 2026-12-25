# 为 DSH 0.3.0-rc.1 备份和恢复会话

仅在复查 `0.2.3-alpha.3` 升级到 `0.3.0-rc.1` 时使用本页的版本号和 SQL。当前源码固定在 [DSH 0.3.0-rc.5](Reference/01-source-ledger.md)。首次安装见[源码教程](../README.md)。其他版本按[宿主升级步骤](../CONTRIBUTING.md#升级-dsh-宿主)核对存储格式。

## 启动和数据

### 第一次打开前

1. 停止读写同一会话目录的所有进程。把日志、附件、设置和 profile 分别复制到备份目录和试迁移目录。确认两个目录与原件互相独立。让共享该目录的读写端一起升级。
2. 确认存储类型。默认存储为 JSONL。旧 V4 读取器可能拒绝打开新版普通分支，原因是分支继承了投递确认，却没有父会话字段。不要改旧日志头或删投递记录。见[上游普通分支迁移说明](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/docs/upgrade-guide/v0.2.1-rc.3/independent-session-forks/guide.zh.md)。
3. 若曾在 `0.3.0-alpha.1` 试装 `@deepseek-ai/dsh-client-ui-rewind`，先按[上游移除指南](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/docs/upgrade-guide/v0.3.0-alpha.1/client-ui-rewind-removed/guide.zh.md)清理对应的 bundle 和 overlay。不要改写已有 `origin: 'rewind'` 会话。项目自带的回退命令无需安装该 bundle。
4. 若自行启用了 SQLite，按下节检查完整备份并记录原会话 ID。默认 JSONL 用户直接[验证副本](#验证副本)。

### 仅限 SQLite

已有库为 schema 1 或 2 时，首次打开会升级到 3。旧版不能打开新版数据库。回退需要升级前的备份。

在 schema 3 中，[冷归档会话](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/packages/session/session-persistence-sqlite/README.zh.md#archiving-idle-sessions)的正文可能只保存在归档文件中。只复制数据库，即使会话列表和 ID 齐全，也可能打不开正文。

1. 两份副本都要覆盖完整存储根目录和相关附件。确认两份都包含 `.segments/sessions.sqlite`、同目录下已有的 `sessions.sqlite-wal`、`sessions.sqlite-shm` 和已有的 `.segments/sessions.sqlite.cold/` 归档目录。
2. 确认试迁移副本与原件、备份不共享可写文件或归档路径。无法确认时停止。试迁移期间不要再打开原件或备份。在试用配置中把存储路径指向试迁移副本，移除提供方配置中已退役的 `frameEvents`。
3. 确认副本已停写。进入**试迁移副本的存储根目录**。只对该副本运行查询。先查版本，再按版本查询会话 ID。把迁移前的完整列表单独保存在本机，不要公开 ID。

   ```sh
   sqlite3 -readonly ".segments/sessions.sqlite" 'PRAGMA user_version;'
   ```

   版本为 `1` 时，查询 `traces`。此版本没有 `session_summary`。

   ```sh
   sqlite3 -readonly ".segments/sessions.sqlite" 'SELECT trace_uuid FROM traces ORDER BY trace_uuid;'
   ```

   版本为 `2` 或 `3` 时，查询 `sessions`。

   ```sh
   sqlite3 -readonly ".segments/sessions.sqlite" 'SELECT session_id FROM sessions ORDER BY session_id;'
   ```

   仅在版本为 `3` 时，另记下已有冷归档会话的 ID，供恢复后核对正文。

   ```sh
   sqlite3 -readonly ".segments/sessions.sqlite" 'SELECT s.session_id FROM sessions s JOIN cold_segments c ON c.segment_id = s.head_segment_id ORDER BY s.session_id;'
   ```

4. 文件打不开、版本不符或查询失败时，停止并核对副本路径和文件名。遇到 `SESSION_STORAGE_LOCKED` 时，先关闭占用进程。核对无误后，按下节启动副本。

### 验证副本

恢复旧会话后，`header.cwd` 仍可能指向原项目。普通分支也可能继承它。更换启动目录不会改写这个字段。保存**当前项目**设置会写入该目录下的 `.dsh-build/settings.yaml`，工具也可能操作原文件。

1. 在专用工作树根目录运行 `scripts/host/run dsh --version`。复验本次历史迁移时输出应为 `0.3.0-rc.1`。当前工作树的预期版本见[版本台账](Reference/01-source-ledger.md)。
2. 确认插件来自该历史工作树。把存储和附件路径指向试迁移副本。路径不明或仍指向原件时停止。
3. 在隔离的 `DSH_HOME` 中启动副本，确认实际加载的配置和数据目录。
4. 使用 SQLite 时，首次启动后不要切换会话或试写。先退出，停止副本上的所有读写。在同一副本的存储根目录重复[只读查询](#仅限-sqlite)。确认版本为 `3`，再查 `sessions`。

   [迁移 SQL](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/packages/session/session-persistence-sqlite/resources/sql/upgrade/1-to-2/insert-sessions.sql)把 `traces.trace_uuid` 写入 `sessions.session_id`。逐项确认原 ID 全部保留。单列新增 ID，核对是否来自换目录启动时自动创建的草稿。总数相同也可能漏掉旧会话。

   默认损坏恢复策略可将损坏的库移到旁边并创建空库。升级失败、版本不是 `3`、原 ID 缺失、新增项来源不明或出现意外空库时，停止迁移并保留备份。核对通过后才重启副本。详见[上游 SQLite 迁移说明](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/docs/upgrade-guide/v0.2.3-alpha.2/sqlite-event-rows/guide.zh.md)。

5. 只在试迁移副本中恢复旧会话。打开冷归档会话可能把正文写回副本的数据库，并移除副本中已还原的归档文件。若原来有冷归档，按记录的 ID 逐一打开并核对正文。目录无法确认、会话打不开或正文缺失时，停止并保留备份。

   旧会话只核对消息、附件和设置。不要续聊、执行命令、保存项目设置或用旧会话及其分支试写。

## 迁移失败时恢复备份

1. 停止访问试迁移目录的所有进程。保留原件、备份和失败的副本。
2. 将升级前的完整备份复制到新的恢复目录。使用与备份匹配的旧版宿主和插件。不要用旧版打开已升级的库。
3. 检查恢复配置中的存储、附件和冷归档路径。任何路径仍指向原件或备份时，不要启动宿主。
4. 只在恢复目录核对会话 ID、消息和附件。打开会话后再次核对 `header.cwd`，不要试写。遇到空库、缺失记录或归档正文无法读取时，保留备份并停止写入。
