# DSH 0.3.0-rc.1 迁移与复验

这次升级的起点是 `0.2.3-alpha.3`。每个工作树单独安装 DSH、pnpm 和插件产物，Node 版本由 [.nvmrc](../.nvmrc) 指定。首次使用空工作树时，直接看[启动教程](start.md)。已有数据时，先保护原件。

## 启动和数据

### 第一次打开前

1. 停止读写同一会话目录的所有进程。保留原始日志、附件、设置和 profile。让共享该目录的读写端一起升级。
2. 确认存储类型。默认存储为 JSONL。旧 V4 读取器可能拒绝打开新版普通分支，原因是分支继承了投递确认，却没有父会话字段。不要改旧日志头或删投递记录。见[上游普通分支迁移说明](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/docs/upgrade-guide/v0.2.1-rc.3/independent-session-forks/guide.zh.md)。
3. 若曾在 `0.3.0-alpha.1` 试装 `@deepseek-ai/dsh-client-ui-rewind`，先按[上游移除指南](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/docs/upgrade-guide/v0.3.0-alpha.1/client-ui-rewind-removed/guide.zh.md)清理对应的 bundle 和 overlay。不要改写已有 `origin: 'rewind'` 会话。项目自带的回退命令无需安装该 bundle。
4. 若自行启用了 SQLite，先按下节备份并记录原会话 ID。默认 JSONL 用户直接[验证副本](#验证副本)。

### 仅限 SQLite

已有库为 schema 1 或 2 时，首次打开会升级到 3。旧版不能打开新版数据库。回退需要升级前的备份。

在 schema 3 中，[冷归档会话](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/packages/session/session-persistence-sqlite/README.zh.md#archiving-idle-sessions)的正文可能只保存在归档文件中。只复制数据库，即使会话列表和 ID 齐全，也可能打不开正文。

1. 停止所有读写。把完整存储根目录和相关附件复制成两份独立副本，一份备份，一份试迁移。确认两份都包含 `.segments/sessions.sqlite`、同目录下已有的 `sessions.sqlite-wal`、`sessions.sqlite-shm` 和已有的 `.segments/sessions.sqlite.cold/` 归档目录。
2. 确认试迁移副本与原件、备份不共享可写文件或归档路径。无法确认时停止。试迁移期间不要再打开原件或备份。在试用配置中把存储路径指向试迁移副本，移除提供方配置中已退役的 `frameEvents`。
3. 确认副本已停写。进入**试迁移副本的存储根目录**。以下命令只对副本运行。先查版本，再按版本查询会话 ID。把迁移前的完整列表单独保存在本机，不要公开 ID。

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
2. 确认插件指向本工作树、存储路径指向副本。
3. 在隔离的 `DSH_HOME` 中启动副本，确认实际加载的配置和数据目录。
4. 使用 SQLite 时，首次启动后不要切换会话或试写。先退出，停止副本上的所有读写。在同一副本的存储根目录重复[只读查询](#仅限-sqlite)。确认版本为 `3`，再查 `sessions`。

   [迁移 SQL](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/packages/session/session-persistence-sqlite/resources/sql/upgrade/1-to-2/insert-sessions.sql)把 `traces.trace_uuid` 写入 `sessions.session_id`。逐项确认原 ID 全部保留。单列新增 ID，核对是否来自换目录启动时自动创建的草稿。总数相同也可能漏掉旧会话。

   默认损坏恢复策略可将损坏的库移到旁边并创建空库。升级失败、版本不是 `3`、原 ID 缺失、新增项来源不明或出现意外空库时，停止迁移并保留备份。核对通过后才重启副本。详见[上游 SQLite 迁移说明](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/docs/upgrade-guide/v0.2.3-alpha.2/sqlite-event-rows/guide.zh.md)。

5. 只在试迁移副本中恢复旧会话。打开冷归档会话可能把正文写回副本的数据库，并移除副本中已还原的归档文件。若原来有冷归档，按记录的 ID 逐一打开并核对正文。目录无法确认、会话打不开或正文缺失时，停止并保留备份。

   旧会话只核对消息、附件和设置。不要续聊、执行命令、保存项目设置或用旧会话及其分支试写。
6. 真实请求可能消耗配额或产生费用。另在隔离测试目录新建会话，核对模型和计费。先[核对会话目录](Reference/sessions.md#核对会话目录)，再发送消息。创建普通测试分支，重启后再核对分支目录。路径不明或指向原项目时停止。
7. 在测试分支续聊。确认它可独立使用，没有新增父字段，也没有产生 `subagent.started`。真正的子代理仍保留创建者关系和通知。

副本符合预期后，再决定是否迁移原件。

## 分支和回退

`/fork` 复制到最近一个 `turn/end`。`/rewind`、`/undo` 和空输入框双 Esc 可选择已结束的回合，确认后保留所选回合。已中止或失败的回合只要有有效的 `turn/end` 也可选。时间线 `f` 只接受成功结束的回合。正在进行的回合不可选。

这些操作都创建独立会话，保留原会话供 `/resume` 恢复。普通分支没有 `parentSession` 或 `origin`，也不会归档原会话。曾由上游实验功能生成的 `origin: 'rewind'` 仍在普通会话列表中显示。

## 本次接口变更

| 功能 | 固定版的接口与结果 |
|---|---|
| 会话与存储 | `@deepseek-ai/dsh-session` 提供类型、ID 和序号。[会话存储包](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/docs/upgrade-guide/v0.2.3-alpha.3/session-store-package/guide.zh.md)提供 Session 实现、日志校验和插件记录的读写接口。 |
| 创建分支 | [只读会话视图](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/packages/core/session-data/src/data.ts#L229)的 `fork(childId, { at, meta })` 由宿主数据服务保存前缀。交接前由插件负责关闭，调用 [`agents.createFromData`](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/packages/core/agent/src/index.ts#L481-L502) 起归宿主管理。 |
| 消息与状态 | 按宿主当前消息投影校验日志。对[停止更新的投影](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/docs/upgrade-guide/v0.2.3-alpha.4/session-projection-stopped-units/guide.zh.md)逐项检查 `meta[key].error`，其余正常项继续显示。 |
| Agent 预设 | 分支沿用来源的有效预设。已有会话的声明和工作目录按宿主规则读取。内建预设的名称与说明跟随语言，自定义文字保持原样。 |

## 原生 /side 的边界

[上游实验 Web 客户端](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/packages/experimental/client-ui-sidechat/src/client/control.ts#L414)通过 `sidechat.fork` 请求按[最新事件](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/packages/experimental/client-ui-sidechat/src/fork.ts#L1-L6)分出侧聊，可包含进行中的回合。[宿主会话控制器](https://github.com/deepseek-ai/deepseek-harness/blob/bb6cdc38265d7e445b9ae6e18ff025cc918a9b87/packages/api/session-controller/src/commands.ts#L74-L83)省略 `atSeq` 时使用最近一个已结束的回合。R0 的 `side-fork` 探针验证后者。控制器的内部文件只用于探针。

[本项目的侧栏](../packages/dsh-build-plugin/src/runtime/side-chat.ts)用进程内公开接口处理 `/side` 和 `/btw`。

| 时机 | TUI 如何处理 |
|---|---|
| 打开或编辑 | 尝试找回已有子会话。空侧栏只保留草稿，浏览文件和命令不会新建子会话。 |
| 首次提交消息或可用的会话命令 | 取提交时最近的 `turn/end`。保留其后的独立事件，遇到 `turn/start`、`agent/inbox/spliced` 或追加的 `user/message` 即停止。没有已结束回合、来源为子代理或已经是侧聊时拒绝创建。 |
| 创建 | 刷新父日志，通过 `readonlyView().fork` 和 `agents.createFromData` 创建侧聊。记录父 ID、来源和继承边界，沿用预设并关联工作区。 |
| 输入与回执 | Rust 共用主聊输入框、选择器和回执处理。动作携带父会话、窗口代次和已知的子 ID。输入、取消、流式帧和日志归对应 Agent。 |
| 发现与执行命令 | 通过 `agent.ctx.get('commands')` 注册插件命令。用 `list(agent)`、`commands/change` 和 `execute(agent, line, attachments, signal)` 发现、刷新和执行。[菜单和直接输入](../packages/dsh-build-plugin/src/commands.ts)都核对命令定义的作用域。技能按目标 Agent 的预设和目录解析。 |
| 结束与重开 | 明确结束后，`appendPluginRecord` 将子 ID 写入父日志。冷恢复用 `sessionQuery.listSessions` 按父 ID 和来源过滤，跳过已结束段，再用 `agents.resume` 恢复。 |

## 后续版本

升级到其他版本时，按[宿主升级复验步骤](guides/upgrade-host.md)重新核对接口、构建、数据和终端结果。当前版本的准备回执不能证明下一版可用。
