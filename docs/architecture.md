# 架构

DSH 管会话、命令、权限和持久化。TypeScript 插件把宿主事件整理成终端能显示的内容。Rust 管输入和画面。三者在同一进程里运行。

切换会话时，窗口可以换目标，已经发出的操作仍属于原会话。界面能从会话日志（Session Log）重建历史。草稿、焦点和正在等待的审批各有自己的保存位置。

## 语言边界

![DSH、Cordis 插件与 Rust 界面在同一进程中通过 Node-API 交换事件和操作](assets/architecture.svg)

| 模块 | 负责的工作 |
|---|---|
| [index.ts](../packages/dsh-build-plugin/src/index.ts) | 注册 Cordis 插件，绑定入口与服务。 |
| [lifecycle.ts](../packages/dsh-build-plugin/src/lifecycle.ts) | 启动会话，重放日志，建立终端界面。 |
| [actions.ts](../packages/dsh-build-plugin/src/actions.ts) | 将用户动作转换为宿主操作。 |
| [runtime/](../packages/dsh-build-plugin/src/runtime/) | 管理活会话、会话切换、退出和诊断。 |
| [bridge.rs](../crates/dsh-build-tui/src/bridge.rs) | 在 Node-API 边界接收展示事件，回传用户动作。 |
| [tui/](../crates/dsh-build-tui/src/tui/) | 管理窗口、输入焦点、面板和界面状态。 |
| [terminal/](../crates/dsh-build-tui/src/terminal/) | 管理终端状态、屏幕和绘制输出。 |

TypeScript 通过 Cordis 公开接口调用宿主服务，向 Rust 发送 `PresentationEvent`。Rust 返回 `TuiAction`，不访问 Cordis Context。双方的字段定义见 [types.ts](../packages/dsh-build-plugin/src/types.ts) 和 [dto.rs](../crates/dsh-build-tui/src/dto.rs)。

终端与宿主之间只通过进程内 Node-API 通信。内部连接禁止使用 HTTP、JSON-RPC、`dsh web` 或 `dsh-headless`。账号登录的本机回调由宿主另行处理。

### 保持进程内接入

Cordis 插件和 DSH 共用服务、事件和模块实例。由宿主判断命令能否执行、谁能批准、结果写到哪里，Rust 就无需再实现一套权限检查、命令解释和持久化逻辑。

### Agent 预设与工具

[根配置](../packages/dsh-build-plugin/cordis.patch.yml)在 DSH `0.4.0-rc.2` 的 `base` 上装配工作区、文件引用、Office 支持和终端等服务。Team 工具由 `base` 注册，跟随根开关。模型查历史的实验工具默认关闭。用户的会话检索不依赖模型查历史。

[四个预设](../packages/dsh-build-plugin/agent-presets.patch.yml)按 Agent 装配工具。下表列出差异，实际可用性还受服务和权限约束。

| 预设 | 提问、进度、交付、调度工具声明、插件管理 | 文档工具 | Cordis 工具 |
|---|---|---|---|
| `standard` | 有 | 有 | 有 |
| `ptc` | 有，通过程序调用工具 | 有 | 无 |
| `cordis` | 有 | 无 | 有 |
| `minimal` | 无 | 无 | 无 |

- `present` 只由预设注册。[用户设置](../packages/dsh-build-plugin/src/runtime/deliverables.ts)关闭交付时，Agent 工具权限同时阻止直接调用和 PTC 内的调用。已交付的文件继续从日志投影。
- 插件管理要求 `profileContext` 和相应权限。未装配插件市场和多来源 MCP 导入。`cordis` 排除 `official-plugins` 和 `personalized-pages` 两项技能。
- 目前没有组件负责在任务到期时激活目标会话。根配置未启用 `schedule` 服务，不能通过这些预设创建定时任务。

## 时间线数据流

### 从同一日志恢复

工具结果会先在当前窗口出现，恢复会话时又会重放。两次显示要认出同一次调用，也要分清内容相同的两次执行。Session Log 保留事件身份和先后顺序，切换、回放和分支都能找到原调用。运行状态只补充当前画面。调整显示级别后，展开详情或切到调试视图仍可核对原事件。[缓存](#复用历史)只减少重读和重绘。

1. TypeScript 从 Session Log 读取持久事件，通过公开订阅接收运行状态。[event-fold.ts](../packages/dsh-build-plugin/src/event-fold.ts) 和 [projection.ts](../packages/dsh-build-plugin/src/projection.ts) 把两类输入转成展示事件。工具调用和结果按调用 ID 配对。相同命令可以有多次执行。
2. [batcher.ts](../packages/dsh-build-plugin/src/batcher.ts) 合并实时投递。持久消息带会话 ID 和日志序号。序号出现缺口时，Rust 请求同一会话重新同步。
3. Rust 排除其他会话和过期窗口的数据。[TimelineModel](../crates/dsh-build-tui/src/tui/timeline/) 按固定顺序处理控制与持久事件。会话模块重置和绑定画面，回合模块管理计时与重试，滚动历史模块记录待写行和已写位置。
4. [绘制层](../crates/dsh-build-tui/src/render/frame/)按显示设置绘制可见节点。布局模块给两种显示模式分配空间，浮层模块决定覆盖顺序。文字行共用 [primitives.rs](../crates/dsh-build-tui/src/render/primitives.rs)，样式角色来自 [theme.rs](../crates/dsh-build-tui/src/theme.rs)。

### 临时输出与持久消息

`agent/assistant-stream` 是临时增量。Rust 可以合并增量，但要保留最新内容。已处理的持久日志最高序号称为水位。临时帧不能推进这个序号。持久的 `assistant/attempt` 单独装配，取代同一次尝试的临时内容。审批、提问和取消优先于绘制增量。

输入历史和时间线消费同一组实时与重放事件。聊天和队列只认日志中实际送达的人类 `user/message`。内联 Shell 从收件箱记录恢复。`Ctrl+C` 暂存的草稿按会话留在进程内。

### 初始重放和实时投递

[投递实现](../packages/dsh-build-plugin/src/lifecycle.ts)按重放事件数和截止序号选择通道。实时持久事件的环形队列可容纳 4,096 条。

| 重放条件 | 投递方式 |
|---|---|
| 不超过 2,048 条，或没有非零持久截止序号 | 采用 `direct`。直接启动时，`startTui` 先交付控制事件，随后 `pushEvents` 交付短重放。重绑时才可用一次 `pushEvents` 合发两者。 |
| 超过 2,048 条且有持久截止序号 | 先发控制事件，再用专用历史批分片交付，绕过实时队列。 |
| 大批没有可用的历史通道 | 直接报错。不能退回 `direct` 或塞进实时队列。 |

专用批次用 `(sessionId, generation)` 标识窗口。`generation` 是窗口代次，用来区分同一会话先后两次绑定。

1. `beginHistoryBatch` 声明截止序号。`pushHistoryChunk` 分片传送历史。同窗口的实时帧先缓冲。
2. 只有 `sealHistoryBatch` 确认接收后，整批历史才可交付，水位推进到声明的截止序号。Rust 在批末重建一次展示数据，再交付历史没有覆盖的实时帧。
3. `session_reset`、新批次开始或代次变化会取消未封批的数据。被替换的发送方迟到时，旧的封批请求会被拒绝，不能取消新批次。
4. 开批、分片或封批被拒时，插件通过同一专用通道完整重试一次。再次被拒则报错，不发布目标窗口或更新已读进度。见[投递测试](../packages/dsh-build-plugin/tests/history-batch-transport.test.ts)和[原生边界测试](../packages/dsh-build-plugin/tests/history-batch-contract-napi.test.ts)。

直接启动先检查通道，再接管终端。启动后若投递失败，插件释放原生绑定，撤销就绪状态。两种失败都移除本次新建的活会话条目，清理监听和定时器。

## 会话交接与恢复

[活会话表](../packages/dsh-build-plugin/src/runtime/state.ts)按会话 ID 找到当前实例。实例持有 Agent 句柄、模型选择、订阅、待确认请求、提交队列和回执。主时间线一次只显示一个会话。切走后，图片准备、待发消息和后台任务都留在原实例。回调结算时核对原实例，更新画面时再核对窗口代次。同一 ID 重新打开也不能接收旧实例的回执。

[离开判断](../packages/dsh-build-plugin/src/runtime/resume-guard.ts)按操作区分能保留和会失去的内容。Rust 提供当前和隐藏编辑器的草稿与表单，[插件](../packages/dsh-build-plugin/src/runtime/leave.ts)核对在途提交、待发消息、请求、回合、作业、终端和 Shell。保留原实例的切换允许后台继续投递。归档遇到未交付内容、活动或无法确认的状态就停止，调用宿主时也不要求代停。恢复后重新读取归档和置顶状态。

### 打开会话列表

启动时认领草稿与 `/resume` 共用进程内的 [SessionCatalog](../packages/dsh-build-plugin/src/runtime/session-catalog.ts) 和[摘要读取](../packages/dsh-build-plugin/src/runtime/resume-summary.ts)。活会话读取宿主列表元数据，历史会话用同一份只读日志取得宿主投影。只有宿主的 `blank` 决定草稿标记。自动接手还要检查输入、上下文、归档和写租约。输入框草稿独立保存。

[启动逻辑](../packages/dsh-build-plugin/src/runtime/session-startup.ts)先核对候选草稿的日志版本，再由 `agents.resume` 取得写租约并修复中断的回合。插件在 `setup` 中恢复预设并检查日志、Shell 和输入状态，在同步 `commit` 时复核会话身份、工作区绑定、归档、草稿标志、回合边界和收件箱。候选变动或已被占用时，自动认领可以尝试下一项。

显式恢复失败时保留原错误。旧记录没有预设时取生效默认值，指定的预设未安装时报告缺失。

| 操作 | 会话列表读取什么 |
|---|---|
| 首次打开 | 按项目和工作树划分会话。先读完当前项目涉及的整棵分支树，确定排序、父标题和未读数。无法判定当前项目时读完全部会话。 |
| 停留在**当前项目**或**当前工作树** | 普通搜索和轻量刷新不补读其他树。置顶或归档存储发生变化时，全量刷新可能读取其他项目。 |
| 首次切到**全部**或**已归档** | 若列表仍不完整，Rust 发出带本次打开标识的 `resume-load-all`。插件读取剩余内容并发送完整列表。加载中的重复请求和其他打开周期的请求无效。 |
| 延后加载失败 | 显示失败状态。离开后再次进入上述范围可重试。重试先显示加载中，若再失败则重新显示失败。 |
| 光标停留 80 ms | 宿主[只读预读](../packages/dsh-build-plugin/src/runtime/resume-prewarm.ts)当前行。JSONL 通过 `readColdSessionLog` 调用 `persistence.open(sessionId, 'read', options)`。修订未变时，按 `Enter` 可复用解码结果。预读不取写锁，一次只读一项。移动、关闭或切换会取消预读，失败不打扰用户。 |

### 全文检索

`sessionQuery` 提供元数据。`sessionSearch` 提供全文检索。Rust 按位置、归档和条件筛出 ID，TypeScript 与当前面板已发布的候选求交。[检索逻辑](../packages/dsh-build-plugin/src/runtime/resume-search.ts)先读 `capabilities()`，再把交集作为 `includeSessionIds` 传给 `stream`。范围先于排序和条数限制。省略 `fields` 以采用宿主配置，续查排除已收到的 ID。插件不补搜 Shell，也不把查询或提供方的原始错误写入普通日志。

TypeScript 按会话 ID 去重，首次命中立即发送整表，之后在命中数翻倍时和本批结束时发送整表。这样逐条到达的同批结果也只需复制线性数量的条目。TypeScript 校验 UTF-16 区间并分段，Rust 按字素和显示列宽裁切片段，按 ID 保持选中项和滚动锚点。

面板、动作、查询、范围和来源帧必须匹配，结果帧序号必须递增。改词、切换范围和关闭面板会取消旧读。只有终帧的 `hasMore` 控制续查，`complete` 单独表示索引覆盖。续查带上原排除集和所有已见 ID，复查沿用该批开始时的排除集，两者都传 `continuation: true`。只在首批索引建立中、面板可见且条件未变时有限次复查。中断和失败保留已到结果。

### 确认切换

恢复、分支和重绕共用[切换协调器](../packages/dsh-build-plugin/src/runtime/session-transition.ts)。以 `/resume` 为例，切换在当前进程内完成。

1. 通过切换条件检查后，先锁定输入，再异步校验目标。当前会话无需重开。已在运行却不在本进程活会话表中的目标不能接管。拒绝切换时释放输入锁。
2. 把源日志刷到存储。解除源窗口的显示绑定，保留源句柄、会话订阅和任务。活目标直接重绑，冷目标由宿主恢复。
3. 先交付 `session_reset` 等控制事件，再处理重放内容。原生端接受后，插件才发布目标 ID 和代次。只有切换提交后才更新目标的打开时间。
4. Rust 应用控制事件，按会话换回进程内的草稿。TypeScript 协调器决定何时冻结和恢复输入。Rust 输入锁随 `session_reset` 重绑或释放，不等待历史批封批。

切换失败时，插件按窗口地址撤销预览。源窗口尚未解绑时只恢复输入。已经解绑时重新绑定仍存活的源句柄，重放源历史并恢复草稿。源窗口也无法恢复时，执行退出清理并归还终端。

补齐缺失事件的请求、应答和宿主主动同步都携带同一个窗口地址。重置会清除旧窗口的请求和延迟事件。Rust 应用快照后只更新匹配窗口的接收水位。

重绑时先核对宿主记录、实际收件箱、仍有效的请求和状态快照，再消费水位后的事件。原请求和消息的关联丢失时，[回执表](../packages/dsh-build-plugin/src/runtime/submission-receipt.ts)保留结果未知的原稿供核对。重绑和补齐都不会重新执行写入。

插件只注册一组[释放监听](../packages/dsh-build-plugin/src/runtime/session-release.ts)。`workspace/session-stop` 只作用于通知点名且本进程持有的实例。重复通知共用同一次释放，各实例独立刷盘和释放句柄。当前实例被释放时窗口转为只读，本地原稿可复制。无论释放完成还是超时，都要等宿主的 `workspace/session-deleted` 才按确认移除的 ID 失效记录。

### 日志身份

同一个会话 ID 可能对应多代文件。为避免逐行遍历所有项目，[JSONL 索引](../packages/dsh-build-plugin/src/runtime/resume-log-index.ts)先扫描日志根目录。第 0 代是 `session.jsonl`，其余为 `session.vN.jsonl`，`N` 是无前导零的正整数。索引按配置识别 `.zstd`，选最高代。

每次读取目录前后都要比较修订。再次打开时，插件复查清单中的路径、目录和文件。任一变化都会触发重扫。目录不可读、扫描不完整或无法取得修订时，插件放弃复用清单。跨项目重复 ID、大小写别名、旧平铺文件或编码冲突都交给宿主 `stat(id)` 核对。

V4 摘要取决于自身文件修订。迁移 v0 至 v3 日志还要读取其他文件，所以旧行的键另含全部旧文件的集合摘要和每个直接子代理所选文件的修订。集合包括已有 V4 替代的旧文件。无关 V4 变化只需重扫。旧文件改写，或直接子代理新增、改写或换代，会使相关摘要失效。缺少身份依据时由宿主核对。

### 复用历史

三种缓存都可从日志重建。缓存命中不能授予会话写入权。

| 缓存 | 复用条件 | 失效时的处理 |
|---|---|---|
| [列表摘要](../packages/dsh-build-plugin/src/runtime/resume-summary.ts) | 读取前后的文件、目录和迁移依赖修订一致，返回修订与枚举相符。宿主已确认 `blank`，草稿还要查清待处理输入。 | 读取期间出现新一代日志时，结果只用于当前画面。下次重新读取。 |
| [Rust 历史前缀](../crates/dsh-build-tui/src/tui/history_cache.rs) | 按会话 ID 保存纯历史和输入记录。边界序号、事件类型、时间、展示版本和[前缀摘要](../packages/dsh-build-plugin/src/history-prefix.ts)都匹配，后续事件不会改写前文。 | 日志截断、正文改写或前缀缺失时完整重放。混入临时帧时不缓存该前缀，下次完整重放。草稿、焦点、审批和终端状态不随前缀恢复。 |
| [磁盘预览](../packages/dsh-build-plugin/src/runtime/resume-viewport.ts) | 宿主确认写入后再次核对日志身份。会话、路径、修订、展示版本和工具指纹一致。持久帧序号递增，首尾匹配，用户正文非空。 | 损坏或超限时放弃整份预览。绑定失败只清除对应窗口的画面。宿主拒绝冷打开时删除对应文件。 |

[目录缓存](../packages/dsh-build-plugin/src/runtime/session-catalog.ts)把摘要和格式错误分别存在 DSH 缓存目录的 `dsh-build/resume-summary-v3.json` 和 `dsh-build/resume-summary-v3-unreadable.json`。只有路径和修订吻合的 `SessionFormatUnsupportedError` 可缓存，迁移版本变化后失效。局部加载保留未访问项目，完整扫描后才清理旧键。写入失败或写入时数据又变，下一次 `flush()` 重试。

Rust 按最近使用时间淘汰前缀，默认最多 8 项，估算总量 64 MiB。单项超出预算时跳过。专用历史批命中后只传 `seq > appliedSeq` 的增量。修改前缀帧结构或摘要编码时，须递增 `HISTORY_PROJECTION_VERSION`。内联 Shell 仍有[输入历史重复的已知差异](#内联-shell-与用户终端)。

预览写入上限为 16 KiB，读取时拒绝超过 64 KiB 的文件。最多保留 24 项，总预算 32 MiB。只有 Fullscreen 在新窗口中先显示日志末尾。预览不推进已读位置或日志水位，正式重放会整体替换预览。

Minimal 直接写入终端历史，无法凭日志序号推断已经打印的行。它按会话记录实际写入的块，切回时补回前缀并去重。收到增量批时，它从序号 0 请求完整重放。

### 分支、模型和推理档位

`/fork` 取最近的 `turn/end`。`/rewind`、`/undo` 和双 Esc 取用户选中的 `turn/end`。时间线 `f` 取所选回合的 `turn/end.seq`，包含该事件。三者都切到独立的普通分支。[侧栏对话](Reference/sessions.md#侧栏对话)还保留回合结束至下次输入前的独立事件，单独记录父 ID 和 `side` 来源。

[回合投影](../packages/dsh-build-plugin/src/projection.ts)只从已追加的正式 `assistant/message` 读取非空白正文。实时显示、历史回放、快捷键说明与 `f` 使用同一个 `TurnEnd.timeline_branch()` 结果。崩溃修复的 `interrupted` 禁用。有正文的用户中止、报错、输出达上限均可选。窗口权限单独读取，历史缓存不能授权。

[创建分支](../packages/dsh-build-plugin/src/runtime/session-fork.ts)前先刷盘，再对所选截点调用 `buildForkCreation`。宿主校验种子日志后，插件在内存中读 `inbox` 投影。投影必须已注册、无错误、覆盖到种子末尾，且 `next-turn` 和 `next-step` 均为空。再次核对窗口、活实例、日志版本和 `session/fork` 权限后，才调用同一只读视图的 `fork`。交接前失效由插件关闭子数据。调用一次 `agents.createFromData` 后由宿主接管。

[切换流程](../packages/dsh-build-plugin/src/runtime/session-transition.ts)保留原句柄和草稿。工作区只按 `resolveBySession` 的直接登记核实。来源有归属时，子项登记并回读后才能进入。切换失败时回到原窗口，已保存的子项保留并报告 ID 和登记状态。创建来源提示只随当次切换投递。已有的 `origin: 'rewind'` 仍按普通会话读取。

`/model` 与 `/effort` 共用[模型目录](../packages/dsh-build-plugin/src/runtime/model-catalog.ts)。提供方的 `listModels` 决定可选集合，`resolveModelInfo` 返回的 `reasoning.efforts` 和 `inputModalities` 决定档位和图片能力。确认前重新核对目录成员和 `resolveCallConfig`。**提供方默认**省略档位字段，适配器为本次请求补出的值不会写回选择。

[模型面板](../packages/dsh-build-plugin/src/runtime/model-panel.ts)按窗口、会话实例、面板编号和读取版本丢弃过期结果。`llm/adapters-updated` 重建目录，`llm/models-updated(provider)` 只替换对应提供方的读取。Rust 按提供方和模型 ID 保留浏览位置，失效项等待用户重选。

当前会话用 `agent.model.current/select` 读写，影响之后准备的步骤。只有选择**已保存默认**并确认后，才调用 `agentDefaultModel.saveSelection`。插件核对 `currentSelection()` 及配置编辑器中该条目的完整值。宿主省去与继承值相同的覆盖时，核对该条目的继承值。写入结果无法确认时，单独报告当前选择和保存状态。

### 辅助任务

[`/aux-model`](../packages/dsh-build-plugin/src/runtime/auxiliary-panel.ts) 复用模型目录，用宿主的 `auxiliaryModel.list()` 读取已注册任务，用 `previewAutomatic()` 解析生效候选表。目录查询失败与成功返回空列表分开处理。[任务投影](../packages/dsh-build-plugin/src/config/auxiliary-model.ts)分别计算偏好、启用条件、路由和档位。任务声明、目录、配置、权限预设或主模型变化时更新打开的面板。[Rust 面板](../crates/dsh-build-tui/src/tui/auxiliary.rs)保留筛选词和草稿。确认只携带已预览请求的编号和版本，执行前还要核对最新目录与实值。

## 设置编辑

[配置档表单](../packages/dsh-build-plugin/src/config/profile-settings.ts)从 `settings.describe({ redactSecrets: true })` 提取明确开放的非秘密字段。调用方固定命名空间、字段名和校验函数。[保存入口](../packages/dsh-build-plugin/src/actions/config.ts)把已确认的差异转换为单次 `mutate`，传入读取的版本号，用 `unset` 恢复继承。写后分别检查 `user` 和 `value`。冲突要重新确认，回执未知时先回读，同一配置档条目的写入尚未结束时禁止重发。

**设置**、**消息显示**和**状态栏**面板共用保存流程。TypeScript 给出各层显示值、显式设置的比较基线、宿主版本和中英文标签。Rust 负责预览，插件负责确认实际写入。

| 时机 | 谁决定结果 |
|---|---|
| 用户修改字段 | Rust 立即发 `config-save`，携带来源会话、窗口代次、请求编号、范围、字段基线和目标值。连续修改无需等上一笔回执。 |
| 接收请求 | [动作处理器](../packages/dsh-build-plugin/src/actions/config.ts)核对来源和递增编号，固定会话存储、项目文件路径或 profile 写入服务。关闭面板不取消已接收的写入。 |
| 保存 | 同一窗口按收到的顺序处理。[写入逻辑](../packages/dsh-build-plugin/src/config/settings-commit.ts)按目标排队，用项目文件锁和宿主版本检查并发修改。可合并无关字段。同一目标字段被别处改动时报告冲突。 |
| 连续编辑 | 只把本窗口前序预览中已确认、属于同一目标的字段变化计入比较基线。共享写入替换了来源会话的显式覆盖时，后续会话编辑也可按已采用的变化继续。 |
| 超时或回读失败 | 超时可以先显示等待提示。写入完成才继续队列。无法确认的字段单独保留，下一次写入前先读取目标。 |
| 返回结果 | `config_save_result` 按来源地址和编号结束对应预览。仍存活的来源会话采用已确认的修改。当前窗口单独读取面板数据，只重绘可见会话。 |

切换设置范围或重开面板时，Rust 把同一队列里未结算的选择叠加到显示值上。切换会话则清除旧会话的界面预览。已经写入的字段不会因刷新画面失败而变成未保存。

固定版 `@deepseek-ai/dsh-settings` 的 [SettingsForms.write](https://github.com/deepseek-ai/deepseek-harness/blob/29eacede0b60be1d4943f53ab40854d55a207ffd/packages/settings/settings/src/index.ts#L380-L425) 在完成配置编辑后还会调用 `describe()`。若这一步抛错，插件仍回读实际 profile，按字段确认结果。读不到时继续保留待核对记录。相关场景见[设置测试](../packages/dsh-build-plugin/tests/settings-contract.test.ts)。

## 控制事件和工作区面板

读取宿主的 [Session 投影](../packages/dsh-build-plugin/src/runtime/projection-read.ts)时，逐项核对 `getProjections` 返回的 `meta[key]`。某项停止更新时，宿主仍可能返回最后一次成功的值。只采用已注册、没有错误且序号与本次快照一致的项，其余项单独降级。

TypeScript 生产者与 Rust 消费者用同一组实际样例核对控制事件。消费端集中解析稳定字段，保留原始信封和未知字段。测试覆盖真实生产者、合法字段和可降级处理的畸形字段。

| 界面 | 状态来源和操作归属 |
|---|---|
| Todo | 从 Session Log 的 `todo/write` 与回合边界恢复。[todo.rs](../crates/dsh-build-tui/src/work_surfaces/todo.rs) 管交互，[render.rs](../crates/dsh-build-tui/src/work_surfaces/todo/render.rs) 管绘制。 |
| Team 工作台 | [team-session.ts](../packages/dsh-build-plugin/src/runtime/team-session.ts) 按根会话的后代目录和子会话 ID 统计成员，用运行 ID 区分续聊结果。共享任务来自 Team 投影。[snapshot.rs](../crates/dsh-build-tui/src/work_surfaces/snapshot.rs) 校验会话、代次和修订号，子会话 ID 用来核对转写归属。 |
| Team 开关 | 打开和预览不写入。[team-mode.ts](../packages/dsh-build-plugin/src/runtime/team-mode.ts) 先调用根会话的 `agentTeams.setEnabled` 并回读，再通过[共用设置读写](../packages/dsh-build-plugin/src/config/profile-settings.ts) 带版本保存 `agent-team.defaultEnabled`。默认值重试只写第二步。 |
| 成员会话 | 子会话有独立日志、消息 ID 和工具调用 ID。宿主处理可继续成员的用户输入和停止。 |
| 队列 | 已交付条目属于 DSH Inbox，尚未提交的条目保留在本地。编辑按原 ID 替换宿主条目或更新本地条目。只按最新动作序号处理反馈。失败保留原草稿，消费后的退出由宿主状态决定。 |
| 状态与用量 | 读取活会话、宿主状态和宿主提供的用量。 |

列表查询和过滤状态由 [list_input.rs](../crates/dsh-build-tui/src/work_surfaces/list_input.rs) 管理。

### 停止与继续

主动停止时先取消内联 Shell，再调用 `agent.cancel({ kind: 'user' }, { keepInbox: true })`。普通提交在进入 FIFO 时记下 Agent 实例和停止次数。交付前若同一实例已经停止，使用 `send(message, 'next-turn', false)` 保持待发。过期的插话需要重新确认。Rust 分别识别用户中止、回合失败和中断修复。前两种有待发项时允许按 `r`，宿主复核窗口、队列和空闲状态后只调用一次 `wake()`。清空未发项另行判断。

### 内联 Shell 与用户终端

| 输入 | 执行方式 | 离开时发生什么 |
|---|---|---|
| 裸 `!` 或 `/shell` | 同进程 TerminalController 打开用户终端。输入、尺寸、屏幕和确认均绑定会话、终端和本次连接。默认预设没有全局终端列举和读屏工具。 | 切走视图释放输入连接，终端随会话继续。 |
| `!<命令>` | [内联执行](../packages/dsh-build-plugin/src/runtime/inline-shell.ts)调用 DSH Shell 服务。插件按会话登记执行，切回时补发运行状态。 | 关闭会话句柄或退出前取消相关执行并等待结算。结果经宿主收件箱写入 Session Log。 |

[Shell 回放](../packages/dsh-build-plugin/src/runtime/shell-exit.ts)分别核对命令历史和交付状态。首次绑定按消息 ID 对照收件箱、增删记录和已领取消息，区分待领取、已领取、已撤销和状态未知。只有旧检查点时无法确定投递状态。回放只恢复显示，不执行命令，也不调用 `inject`。

产品约定按执行 ID 识别写入收件箱和模型领取的同一条结果。命令文本相同、执行 ID 不同的两次执行应各留一条。

已复现的差异发生在输入历史。若同一次执行的两条记录分居缓存前缀和增量两侧，切回后按 `↑` 可能重复取到同一条命令。[重置逻辑](../crates/dsh-build-tui/src/tui/timeline/session.rs)清空 `shell_history_ids`，[缓存恢复](../crates/dsh-build-tui/src/tui/timeline/events.rs)恢复了输入文本，却没有恢复[去重所用的执行 ID 集合](../crates/dsh-build-tui/src/tui/timeline/composer.rs)。这项差异仍存在。是否重复执行或重复投递给模型，需要另查执行记录和模型请求。

## 界面主题

TypeScript 按会话、项目、profile 的优先级解析主题。Rust 显示尚待保存的选择或宿主确认的值。输入、面板和 Markdown 共用 ratcn 的颜色角色。主题变化会刷新时间线和阅读器缓存。Minimal 已写入终端历史的行保留原色。

可续聊成员优先用自己已采用的设置。需要加载时，宿主用进入成员会话时的有效目录解析项目和 profile。目录来自 Session Query 的 `workingDirectory` 和后续会话事件。宿主在发布成员前把公开的 `subagent.cwd` 写入日志。

打开期间发生目录变化或外部文件写入时，成员保留已采用的主题。首批内容和后续更新携带同一成员身份与对应版本。回到主会话时恢复主会话主题。

### 跟随用户终端

跟随终端主题时，正文和背景沿用终端配色。选中底色标明操作对象，用户气泡区分发言者，鲸尾表示回合是否仍在运行。图像、色深和显示模式影响[实际呈现](Reference/terminal.md#两种界面的显示差别)。

## 终端交互

### 共享交互，保留各自行为

同类交互沿用[固定版 Grok Build](Reference/01-source-ledger.md#固定的上游源码)的做法。选择面板共用光标移动和列表排版。各面板决定确认动作、关闭后的焦点和要清理的状态。DSH 专属操作遵循宿主接口，只在有差异处增加本地处理。

| 界面 | 设计原因 |
|---|---|
| 设置 | 说明放在列表与底栏之间。没有说明时也预留相同行数，移动光标时列表和底栏不会跳动。 |
| 模型、推理档位和 Agent 预设 | 分开标记当前值、默认值和待选值，方便判断选择会影响哪个会话。 |
| 会话树 | 活动状态与未读数需要同时可见，各占独立位置。 |
| 用量 | 先显示上下文和钱包，方便判断能否继续工作。向下浏览可查完整统计。 |

### 布局与命中区域

[FormSheet、ListSheet 和 DocDialog](../crates/dsh-build-tui/src/render/sheet/) 分别绘制编辑行、选择列表、阅读器与详情。`SheetFrameLayout` 统一计算标题、页签、搜索、正文和底栏位置。[modal_sheet.rs](../crates/dsh-build-tui/src/tui/modal_sheet.rs) 保存面板交互状态。鼠标命中使用绘制时生成的矩形。

每帧只保留当前工作区或浮层的 ratcn 输入声明。模型和会话树、Markdown 阅读器及富输入绘制各自内容。浮层把本地 Frame 的 Buffer 交给 ratcn，背景只减亮一次。鼠标移动只更新悬停，点击还要核对业务对象 ID。

Fullscreen 在工作区声明完成后，用最近的指针坐标检查当前帧。ratcn 返回字段位置、条目身份和可见矩形。状态提示根据矩形定位，根据状态快照生成摘要。底部操作区留给输入、状态栏和操作目标。

### 输入路由

- 主输入保留 xAI TextArea 的元素、选区、撤销和显示映射。单行查询和短答案共用 xAI EditBuffer。ratcn 声明树决定谁接收按键、粘贴和鼠标事件。
- 启动时缓存的输入在首帧前顺序回放。活动层、屏幕模式或尺寸变化后，事件循环先重绘，再接收下一条终端事件。
- [面板控制器](../crates/dsh-build-tui/src/tui/sheet_controller.rs)把通用按键转为操作。每页决定可用动作、焦点、查询和返回位置。只有单独按 `Enter` 才返回确认动作。
- 应用处理退出组合键。独占终端直接接收原始事件。极小窗口只开放关闭手势。

### 结果提示

阅读器按实际编辑、滚动和选择结果报告有效动作。公共反馈层清除动作前的提示。Rust 展示模型管理提示的到期与清除。

卡片按 ratcn 的显示宽度换行。产品绘制层提供左色条和状态标记。边框和色条保留主题状态色。文字色按真彩或 256 色输出选择。跟随终端时，文字使用终端默认前景与背景。

提示优先放在面板上方或右侧，按当前可覆盖区域裁切。紧凑窗口限制折行，保留操作目标和底栏。Minimal 只用现有内联视口或已打开的整屏浮层。提示不会要求增加可绘行，也不会写入原生滚动历史。

## 终端与诊断

Raw mode 下 Rust 独占终端。插件暂存宿主控制台输出，归还终端后再写入 stderr。退出时先停止输入和投递，再归还终端。终端恢复后可显示一次无法继续运行的错误。

正常退出前，[退出检查](../packages/dsh-build-plugin/src/runtime/teardown.ts)列出所有受影响的会话和可能丢失的内容。首次提示保留界面。只有同一窗口在 10 秒内确认且待处理内容仍然一致时，才会放弃这些内容。正常退出、挂断和致命错误共用同一次收尾，按顺序停止输入、等待结算、刷盘并核对尾部，释放句柄和原生终端。若主窗口的 `/quit`、`/exit` 或两次 `Ctrl+Q` 退出请求发出后 15 秒仍未收到取消回执或释放通知，Rust 恢复终端并向宿主报告超时。此时不能据此判定宿主已退出或日志已落盘。

每项资源安装后立即登记清理动作。清理时先取走自己持有的资源，再逐项释放。某项失败时其余清理仍继续。主错误和后续清理错误各自保留名称。

仓内终端层基于 `ratatui-core 0.1.2` 发布源码。刷新脚本按多文件布局重放补丁，保留内联视口锚定和原生滚屏。哈希与重放方法见[终端来源说明](../crates/dsh-build-tui/provenance/README.md)。

## 宿主升级

[固定版本和模块绑定](Reference/01-source-ledger.md)使构建、测试与运行使用相同宿主。插件通过声明的 DSH 接口调用服务。会话索引还依赖 JSONL 的物理布局。宿主升级可能改变文件选择和重复 ID 处理，即使接口类型没有变化，也要[复核日志身份](#日志身份)。

[宿主升级步骤](../CONTRIBUTING.md#升级-dsh-宿主)涵盖版本锁定、隔离启动和跨会话检查。
