/**
 * TS 侧轻量 i18n（与 Rust `src/i18n.rs` 同约定）。
 *
 * - **单一事实源**：language 设置项（`dsh-build` namespace 的
 *   `language: system|zh|en`，configStore 三层持久化）。TS 解析 effective
 *   值后：①把 locale 写进本模块（命令文案即时切换）；②经
 *   `status_snapshot.values.locale` 推给 Rust —— Rust 不落盘、不第二存储。
 * - **跟随系统**：设置值 `system`（出厂默认）按环境推断（LC_ALL > LANG，
 *   `zh*` → zh，其他 → en）——与 Rust `locale_from_env` 同语义，同一进程
 *   同一 env，两端在首次推送前即一致。
 * - **英文基准（AGENTS.md Grok-first）**：Grok 有英文原文的键照抄原串；本表只收 TS 拥有
 *   的文案（slash 命令描述/hint/反馈、picker 提示、配置反馈）；键名与
 *   Rust 表一样跨批稳定（4 新增文案沿用）。
 */
import { AsyncLocalStorage } from 'node:async_hooks';
import { localeForSetting, resolveLocaleFromEnv } from './config/language.js';
export { localeForSetting, resolveLocaleFromEnv };
let current = resolveLocaleFromEnv(process.env.LANG, process.env.LC_ALL);
const paneLocale = new AsyncLocalStorage();
export function inWindowLocale(window, run) {
    return paneLocale.run(window.sideParent ? () => localeForSetting(window.languageEffective ?? 'system') : undefined, run);
}
/** 当前 TS 侧 locale（命令文案与 status_snapshot.locale 的取值处）。 */
export function uiLocale() {
    return paneLocale.getStore()?.() ?? current;
}
/** 切换 TS 侧 locale（调用方负责随后刷新命令 registry 与快照推送）。 */
export function setUiLocale(locale) {
    current = locale;
}
/** language 设置项 → 显示名（双语）。 */
export function languageOptionLabel(setting) {
    return t('lang.opt.' + setting);
}
/** 键表：`[zh, en]`。与 Rust 表不同源（TS 只收自有的命令/反馈文案）。 */
const STRINGS = {
    'profile.active': ['当前配置档', 'Current profile'],
    'profile.no_field': ['未开放字段 {field}', 'Field unavailable: {field}'],
    'profile.invalid': ['无法核实设置值', 'Cannot verify this setting'],
    'profile.read_only': ['配置档只读', 'Read-only profile'],
    'profile.unchanged': ['没有改动', 'No changes'],
    'profile.pending': ['仍在等待写入回执，已先回读', 'Awaiting write receipt. Checked current values.'],
    'profile.unknown': ['写入结果未知', 'Write outcome unknown'],
    'history.session_search': ['检索过往会话', 'Search prior sessions'],
    'history.session_event_search': ['检索会话记录', 'Search session events'],
    'history.before_step': ['本会话当前步骤之前', 'Current session before this step'],
    'history.session_trace': ['追溯可见会话关系', 'Trace visible session lineage'],
    'history.session_event_trace': ['追溯记录来源、替换与引用', 'Trace event sources, replacements and references'],
    'history.session_event_read': ['读取一条记录', 'Read one event'],
    'history.neighbors': ['相邻记录仅显示摘要', 'Neighbors are summaries'],
    'history.matches': ['命中 {count} 条', '{count} returned'],
    'history.partial_empty': ['暂未命中', 'No matches so far'],
    'history.empty': ['当前范围未命中', 'No matches in scope'],
    'history.partial': ['索引未齐，可能有遗漏', 'Partial index. Some matches may be missing.'],
    'history.limit': ['已达上限，请缩小条件', 'Result cap reached. Narrow the query.'],
    'history.unavailable': ['目标会话不可用', 'Target session unavailable'],
    'history.search_failed': ['未能完成检索', 'Could not complete the search'],
    'presetStandardDescription': ['处理代码、文件和资料，适合大多数任务。Agent 会按需使用检索、编辑和终端等工具。', 'Work with code, files, and information. Suitable for most tasks, with search, editing, terminal commands, and other tools available as needed.'],
    'presetCordisDescription': ['用对话定制 DSH：让 Agent 编写插件，添加新功能或界面；也能组合工具和提示词，创建自己的模式。', 'Customize DSH through conversation. Let the agent write plugins that add features or UI, or combine tools and prompts to create your own mode.'],
    'model.startup_credentials': ['启动失败{context}。凭据缺失或不可用，请检查当前配置档的提供方、启动环境变量和凭据服务，然后重新启动。', 'Startup failed{context}. Credentials are missing or unusable. Check the provider in this profile, the launch environment and the credentials service, then restart.'],
    'model.diagnostic_hidden': ['诊断内容可能包含凭据，已隐藏', 'Diagnostic hidden because it may contain credentials'],
    'presetMinimalDescription': ['Agent 使用终端和图片读取工具，并支持上下文压缩，适合测试和对比其基础表现。', 'The agent uses a terminal and image reading, with context compaction. Useful for testing and comparing its basic performance.'],
    'presetPtcDescription': ['通过 run_code 批量调用工具，筛选和汇总结果。此预设不提供 Cordis 检查器。', 'Use run_code to call tools in batches and process the results. The Cordis inspector is unavailable in this preset.'],
    'preset.summary.standard': ['处理代码、文件和资料，适合日常任务。', 'Work with code, files, and information.'],
    'preset.summary.cordis': ['通过对话定制 DSH 的功能和界面。', 'Customize DSH features and UI in conversation.'],
    'preset.summary.minimal': ['使用终端、读取图片并压缩上下文。', 'Use a terminal, read images, and compact context.'],
    'preset.summary.ptc': ['批量调用工具，整理和处理结果。', 'Call tools in batches and process the results.'],
    'presetStandardName': ['标准模式', 'Standard mode'],
    'presetCordisName': ['创造模式', 'Creator mode'],
    'presetMinimalName': ['极简模式', 'Minimal mode'],
    'presetPtcName': ['PTC 模式', 'PTC mode'],
    'shell.delivery': ['Shell 结果 · 待领取 {queued} · 已领取 {claimed} · 已撤销 {withdrawn} · 状态未知 {unknown}。未自动重发。', 'Shell results · queued {queued} · claimed {claimed} · withdrawn {withdrawn} · unknown {unknown}. Nothing was resent.'],
    'cmd.exit.claimed': ['已领取但尚未处理的消息', 'Messages claimed before the next step'],
    'resume.exit_only': ['请单独输入 /quit 或 /exit，不带参数或附件。', 'Use /quit or /exit without arguments or attachments.'],
    'resume.releasing': ['会话 {id} 正在停止写入，暂时无法切换。', 'Session {id} is being released. Cannot switch to it.'],
    'resume.released': ['已停止写入 {id}，删除尚未确认。Ctrl+L 复制余稿，Ctrl+R 选择会话，Ctrl+N 新建。', 'Stopped writing to {id}. Deletion is unconfirmed. Ctrl+L to copy drafts, Ctrl+R to choose a session, Ctrl+N for a new one.'],
    'resume.deleted': ['会话 {id} 已删除。Ctrl+L 复制余稿，Ctrl+R 选择会话，Ctrl+N 新建。', 'Session {id} was deleted. Ctrl+L to copy drafts, Ctrl+R to choose a session, Ctrl+N for a new one.'],
    'preset.command': ['选择 Agent 预设', 'Choose an agent preset'],
    'preset.settings': ['新会话默认预设', 'Default agent preset'],
    'settings.display': ['消息显示', 'Message display'],
    'settings.status': ['状态栏', 'Status line'],
    'preset.unavailable': ['Agent 预设不可用', 'Agent presets are unavailable'],
    'preset.list_failed': ['未能读取 Agent 预设：{error}', 'Could not load agent presets: {error}'],
    'preset.missing': ['预设 {id} 已不可用', 'Preset {id} is unavailable'],
    'preset.started': ['此会话已开始。可用 /preset 设置新会话的默认预设。', 'This session has started. Use /preset to set the default preset for new sessions.'],
    'preset.settings_missing': ['未能确认默认预设已保存', 'Could not confirm that the default preset was saved'],
    'preset.settings_not_writable': ['无法写入设置文件，请检查文件权限', 'Cannot write the settings file. Check its permissions.'],
    'preset.switched': ['此会话已切换到{name}', 'Switched this session to {name}'],
    'preset.saved': ['新会话默认预设已设为 {name}', 'Default preset for new sessions set to {name}'],
    'preset.switched_saved': ['此会话及未来新会话使用{name}', 'This session and future sessions use {name}'],
    'preset.save_failed_after_switch': ['{feedback}。未能保存默认预设：{reason}', '{feedback}. Could not save the default preset: {reason}'],
    'preset.save_failed': ['未能保存默认预设：{reason}', 'Could not save the default preset: {reason}'],
    'preset.switch_failed': ['未能切换当前会话的 Agent 预设：{reason}', 'Could not switch this session’s agent preset: {reason}'],
    'model.settings': ['主模型与推理档位', 'Model and reasoning effort'],
    'aux.settings': ['辅助任务与模型', 'Auxiliary tasks and models'],
    'aux.unavailable': ['配置档未提供辅助模型服务', 'Auxiliary models unavailable in this profile'],
    'aux.catalog_unavailable': ['无法读取模型目录，请按 r 重读。', 'Cannot read the model catalog. Press r to refresh.'],
    'aux.tasks_unknown': ['无法核实已注册任务，请重读。', 'Cannot verify registered tasks. Refresh to check.'],
    'aux.effort_invalid': ['模型不支持该推理档，请重选。', 'Unsupported reasoning effort. Choose another level.'],
    'aux.removed': ['模型已移出目录，请重新选择。', 'This model left the catalog. Choose again.'],
    'aux.unknown_route': ['去向未知，请检查目录或主模型，按 r 重读。', 'Destination unknown. Check the catalog or main model and press r.'],
    'model.removed': ['目录中已没有 {model}。请用 /model 重选。', '{model} is no longer listed. Choose another model with /model.'],
    'model.unauthorized': ['提供方未授权。请用 /login 检查登录或密钥后重试。', 'Provider access unavailable. Check sign-in or credentials with /login and retry.'],
    'model.effort_removed': ['原档位已不支持。请用 /effort 重选，或用 /effort auto 沿用提供方默认。', 'The previous effort is unavailable. Choose with /effort or use /effort auto for the provider default.'],
    'model.not_saved': ['当前对话已切换到 {route}。未能确认默认设置已保存。', 'This conversation switched to {route}. Could not confirm that Defaults were saved.'],
    'model.switched': ['当前对话已切换到 {route}，并已设为默认。', 'This conversation switched to {route} and set it as the default.'],
    'model.session_switched': ['已切换模型：{route}。后续准备的步骤生效。', 'Switched model to {route} for steps prepared from now on.'],
    'model.effort_invalid': ['模型 {model} 不支持 {effort}。请选择 {levels}，或用 auto 沿用提供方默认。', 'Model {model} does not support {effort}. Choose {levels} or use auto for the provider default.'],
    'model.no_reasoning_current': ['当前模型不支持调节推理档位', 'This model has no adjustable reasoning effort'],
    'model.effort_no_current': ['先选择模型，再调整推理档位', 'Select a model before adjusting reasoning effort'],
    // 同名 id 跨 provider 歧义（宿主去重仅限单
    // provider）——当前 provider 无命中而多个其它 provider 命中时拒绝并列候选。
    'model.ambiguous': ['多个提供方都提供 {name}：{candidates}。请用 /model 选择。', 'More than one provider offers {name}: {candidates}. Choose one with /model.'],
    // 目录扫描不完整（任一 provider listModels 抛错）
    // 时「唯一可见命中」不作数——可重试拒绝，不凭不完整证据路由。不复用
    // model.ambiguous（其断言复数，此时只是可能不是事实）。
    'model.catalog_incomplete': ['目录读取不完整，无法唯一确定 {name}，请重试或用 /model 列表选择', 'Catalog read was incomplete; cannot uniquely determine {name} — retry or pick from the /model list'],
    'model.catalog_empty': ['模型目录为空，请检查 /login 或提供方设置', 'No models listed. Check /login or provider settings.'],
    'fork.entered': ['已进入分支会话 {id}', 'Opened forked session {id}'],
    'skill.unavailable': ['技能目录暂不可读取，草稿已保留', 'Skill lookup is temporarily unavailable; draft kept'],
    'command.unknown': ['未知命令 {name}（已解析命令不会发送给模型）', 'Unknown command {name} (parsed commands are never sent to the model)'],
    'image.capability_unknown': ['无法确认当前模型是否支持图片', 'Image support could not be confirmed for this model'],
    'image.unsupported': ['当前模型不支持图片', 'The current model does not support images'],
    'image.no_store': ['附件服务不可用，图片未发送，整份草稿已保留', 'Attachment storage is unavailable. Nothing was sent. The full draft is saved.'],
    'image.text_only': ['已只发文字，图片仍在原记录中', 'Text sent. Images are still in the original record.'],
    'image.refused': ['图片提交被拒绝（{code}）：{message} 本次消息未发送', 'Image rejected ({code}): {message} Nothing was sent.'],
    'image.incomplete': ['宿主未返回全部图片，整份草稿已保留', 'The host did not return every image. The full draft is saved.'],
    'image.model_changed': ['图片准备期间模型已变化，未发送，请重新核对', 'The model changed while preparing images. Review the draft before sending.'],
    'image.no_model': ['当前未选定模型，无法提交图片', 'Choose a model before sending images.'],
    'image.not_sent': ['{reason}，本次图片未发送', '{reason}; images were not sent'],
    'resume.guard.protected': ['请先回到原会话处理以下内容。{items}', 'Return to the original session to resolve these items first. {items}'],
    'resume.guard.transition': ["会话切换进行中：请稍候再使用 /resume", "Session switch in progress; wait before using /resume"],
    'queue.steer_not_called': ['未执行插话，原件已保留，不会自动重发', 'Steer was not attempted. Original kept. No automatic resend.'],
    'queue.check_unknown': ['送达未知 · 保留原件，仅核对，不会重发', 'Delivery unknown · Original kept for checking only'],
    'queue.accepted': ['已核实宿主接收了原消息', 'Host acceptance confirmed'],
    'queue.clear_changed': ['可撤项已变化，请重新确认', 'The selection changed. Review it again.'],
    'queue.clear_removed': ['已撤回', 'Withdrawn'],
    'queue.clear_failed': ['未撤回', 'Still queued'],
    'queue.clear_unknown': ['撤回结果未知', 'Withdrawal unconfirmed'],
    'queue.clear_skipped': ['已变化，跳过', 'Changed, skipped'],
    'queue.cancelled': ["已撤回队列条目", "Queue entry withdrawn"],
    'queue.gone': ["未确认撤回，请核对队列", "Withdrawal unconfirmed. Check the queue."],
    'queue.not_steerable': ["条目已开始、已不存在或当前不在运行", "The entry has started, no longer exists, or no turn is running"],
    'queue.not_editable': ["条目不可编辑或已开始/不存在", "The entry cannot be edited or has already started/disappeared"],
    'queue.not_viewable': ["条目不可查看或已开始/不存在", "The entry cannot be viewed or has already started/disappeared"],
    'queue.updated': ["队列条目已更新", "Queue entry updated"],
    'queue.sent_steer': ["已排到下一步", "Queued for the next step"],
    'queue.sent_followup': ["已追加到下一回合队列", "Added to the end of the next-turn queue"],
    'queue.send_failed_restored': ["派发失败，条目仍在队列", "Send failed; the entry is still queued"],
    'queue.send_failed_restored_idle': ['派发失败，条目仍在队列，尚未请求继续', 'Send failed. The entry is still queued and has not been resumed.'],
    'queue.send_failed_discarded': ["派发失败，条目已被取消", "Send failed; the entry was canceled"],
    'queue.send_failed_uncertain': ["送达未知，按 v 核对原件，不会重发", "Delivery unknown. Press v to check the original. No automatic resend."],
    'queue.send_failed_lost': ["插话未成功，原件已保留，按 v 核对", "Steer failed. Press v to check the original."],
    // Stage 4 the paused queue after a failed turn. Each receipt names what
    // the host actually did; claimed rows are never counted as resumed.
    'queue.stale_window': ["队列操作来自旧窗口，已忽略", "Queue action came from a stale window; ignored"],
    'queue.resume_none': ['没有等待继续的消息', 'No messages are waiting to resume.'],
    'queue.resume_running': ['当前回合还未结束', 'The current turn has not ended.'],
    'queue.resume_stopped': ['已再次停止，按 r 可继续', 'Stopped again. Press r to resume.'],
    'queue.resume_failed': ['继续结果未知，请核对队列', 'Resume unconfirmed. Check the queue.'],
    'submit.steer_expired': ['本轮已停止，请重新确认插话', 'This turn stopped. Confirm the steer again.'],
    'queue.clear_done': ["已撤回 {n} 项", "Withdrew {n} queued entries"],
    'submit.accepted': ['本次已接受；不会自动重发', 'Submission accepted; it will not be resent automatically'],
    'submit.not-accepted': ['本次未接受', 'Submission was not accepted'],
    'submit.full': ['提交记录已满，本次未发送。请先核对待处理的提交。', 'Submission history is full. Nothing was sent. Check pending submissions first.'],
    'submit.retired': ['提交编号已过期，本次未发送。请核对原记录。', 'This submission ID has expired. Nothing was sent. Check the original record.'],
    'submit.unknown': ['接受状态未知；勿盲目重发', 'Acceptance is unknown; do not resend blindly'],
    'submit.preparation_cancelled': ['已取消准备，未发送', 'Preparation cancelled. Nothing was sent.'],
    'submit.expired': ["提交已过期（会话已切换），未发送", "Submission expired after a session switch; nothing was sent"],
    'quote.invalid': ["引用目标或原文已失效", "Quote target or source no longer valid"],
    'copy.timeout': ["上次复制尚未确认结束，已暂停复制", "Copy paused until the previous write finishes"],
    'copy.disconnected': ["复制目标已失效", "Copy target unavailable"],
    'copy.large': ["选区过长，无法发送至终端", "Text too long for terminal copy"],
    'copy.empty': ["没有可复制的内容", "Nothing to copy"],
    // copy <N> 的 TS 投影折取反馈。文案与 Rust 表
    //  （copy.no_turn / copy.scope_turn）逐字一致，两条复制路径呈现同一文案。
    'copy.no_turn': ['没有第 {n} 回合可复制', 'No turn {n} to copy'],
    'copy.scope.turn': ['回合 {n} 全文', 'turn {n} in full'],
    'model.unavailable': ['模型服务不可用。请检查 /doctor 后重试。', 'Model service unavailable. Check /doctor and retry.'],
    'model.capability_unavailable': ['模型目录暂不可用。请检查 /doctor，稍后重试 /model。', 'Model catalog unavailable. Check /doctor and retry /model.'],
    'permission.unavailable': ["当前组合不提供权限控制", "Permission controls are unavailable in this composition"],
    // 危险确认送 TS 复验失败（代际/在场性/危险等级不符）→
    // 错误卡 + 重推列表。
    'permission.confirm_stale': [
        '确认已失效：权限目录已变化，列表已刷新，请重新确认',
        'Confirmation expired: the permission catalog changed — the list was refreshed, please confirm again',
    ],
    'fork.pending': ['这里仍有待发消息，请换一个截点', 'Messages may still be queued here. Choose another point.'],
    'fork.interrupted': ['中断恢复的结尾不能分支', 'Cannot fork a crash-recovered turn.'],
    'fork.no_text': ['此回合没有已定稿的文字回答', 'This turn has no finalized text reply.'],
    'fork.denied': ['没有此会话的分支权限', 'You cannot fork this session.'],
    'fork.workspace_changed': ['无法核实工作区关联，请重新查看会话详情', 'Could not verify the workspace. Check session details again.'],
    'session.created_failed': ['会话 {id} 已创建，{binding}。{reason}', 'Session {id} was created. {binding}. {reason}'],
    'session.bound': ['已登记到工作区 {id}', 'Registered in workspace {id}'],
    'session.unbound': ['未登记到工作区', 'No workspace registration'],
    'session.binding_unknown': ['工作区登记状态未知', 'Workspace registration unknown'],
    'fork.no_boundary': ['首个回合结束后即可创建分支', 'Cannot fork until a turn ends in this session.'],
    // （外部）：显式 boundary / action 盖章的
    //    fail-closed 拒绝文案（合同：unknown/stale boundary、过期确认
    //    一律可见拒绝）。
    'fork.stale_boundary': ['fork 失败：所选回合边界已失效，请重新打开选择器再试', 'Cannot fork: the selected turn boundary is stale; reopen the picker and try again'],
    'fork.stale_revision': ['无法分支：会话状态已变化，请重新打开再试', 'Fork refused: the picker projection is stale; reopen the picker and try again'],
    'fork.stale_identity': ['fork 已拒绝：该确认来自过期会话状态，请在当前会话重试', 'Fork refused: that confirmation came from a stale session surface; retry in the current session'],
    // transition 窗口内的残留 branch 确认可拒绝绝。
    'fork.switch_in_progress': ['已拒绝：会话切换进行中，请等切换完成后重试', 'Refused: a session switch is in progress; retry after it settles'],
    'fork.switching': ["正在切换到子会话…", "Switching to the child session\u2026"],
    'fork.rolled_back': ["分支切换失败，已返回原会话", "Branch switch failed; returned to the original session"],
    'model.expired': ["模型选择已过期，请重新打开 /model", "Model selection expired; reopen /model"],
    'model.session_expired': ["模型选择已过期（会话已切换），未保存", "Model selection expired after a session switch; nothing was saved"],
    // saveSelection settle 分流——失败推非阻塞错误
    // 卡（含原因摘要），不回滚本次会话应用。
    'model.save_failed': ['当前对话已切换到 {route}。未能保存默认设置，请检查配置档写入权限后重试。', 'This conversation switched to {route}. Could not save Defaults. Check profile write access and try again.'],
    'side.operation_attachments': ['侧栏对话管理命令不接受附件', 'Side conversation management commands do not accept attachments'],
    'side.question_hint': ['问题 | close | new', 'question | close | new'],
    'side.usage': ['用法：/btw [close | new]', 'Use /btw [close | new]'],
    'side.close': ['结束这一段', 'End this conversation'],
    'side.new': ['新开一段', 'Start a new conversation'],
    'side.no_running': ['本段没有正在进行的回合', 'No turn is running in this conversation'],
    'side.no_tool': ['本段还没有工具详情', 'No tool details in this conversation yet'],
    'side.absent': ['当前没有侧栏对话', 'No side conversation is open'],
    'cmd.side.desc': ['打开当前会话的侧栏对话', 'Open a side conversation'],
    'side.background': ['主对话已停止，/btw 侧聊可能仍在后台运行。恢复主对话后可查看或停止。', 'Main chat stopped. /btw may still be running. Resume the chat to view or stop it.'],
    'side.background_parent': ['主对话 {id} 已停止，/btw 侧聊可能仍在后台运行。恢复主对话后可查看或停止。', 'Main session {id} stopped. Its /btw side chat may still be running in the background. Resume the main session to view or stop it.'],
    'side.busy': ['侧聊正在创建、关闭或释放。原稿已保留，请稍后再打开 /btw。', 'Side chat is opening, closing or being released. Your draft is kept. Try /btw again later.'],
    'side.conflict': ['无法确认唯一可用的侧聊或写入者。原稿已保留，请核对侧聊和归档状态。', 'Cannot verify a unique side chat and writer. Your draft is kept. Check side chats and archive status.'],
    'side.reopen': ['原侧聊仍在后台。原稿已保留，请先打开 /btw 核对。', 'A side chat is in the background. Your draft is kept. Open /btw to check it first.'],
    'side.close_unknown': ['侧聊已停止输入，关闭记录是否保存尚未确认。请核对主对话记录。', 'Side chat input stopped. The close record may not have been saved. Check the main session log.'],
    'side.unavailable': ['宿主会话服务不可用', 'Session services are unavailable'],
    'side.main_action': ['请收起侧栏对话，在主窗口执行此操作', 'Hide side chat to use this action in the main window.'],
    'side.main_command': ['/{name} 作用于主窗口，请收起侧栏对话后使用', '/{name} acts on the main window. Hide side chat to use it.'],
    'side.no_turn': ['请先在主聊完成一轮对话', 'Complete a turn in the main chat first'],
    'side.subagent': ['无法从子代理开启侧栏对话', 'A subagent cannot start a side conversation'],
    'cmd.shell.desc': ['打开或关闭当前会话的持久终端', 'Open or close this session’s persistent terminal'],
    'terminal.usage': ['用法 /shell close。输入 ! 打开 Shell。', 'Use /shell close to end the Shell. Enter ! to open it.'],
    'terminal.closed': ['已关闭 Shell', 'Shell closed'],
    'terminal.none': ['当前会话没有 Shell', 'This conversation has no Shell'],
    'terminal.closing': ['正在关闭 Shell', 'The Shell is closing'],
    'terminal.session_changed': ['会话正在切换，Shell 输入已保留', 'The conversation is changing; Shell input was kept'],
    'shell.unavailable': ['当前会话未提供 Shell 执行能力', 'Shell execution is unavailable in this session'],
    'shell.result_unsaved': ['Shell 结果未加入会话历史', 'Shell result was not added to the conversation history'],
    'shell.denied': ['沙箱拒绝了 Shell 命令', 'The sandbox denied the Shell command'],
    'terminal.history_failed': ['命令已提交，未能保存到输入历史', 'Command sent. Could not save it to input history.'],
    'terminal.input_limit': ['Shell 输入超出缓冲区限制', 'Shell input exceeded the buffer limit'],
    'terminal.read_only': ['Shell 当前不可写', 'This Shell is currently read-only'],
    'terminal.failed': ['Shell 出错：{error}', 'Shell error: {error}'],
    'terminal.delivery_unknown': ['无法确认 Shell 是否收到指令，请先打开终端确认。{error}', 'Could not confirm that the Shell received the command. Check the terminal before sending again. {error}'],
    // host-facts：image/offload 卸载态的 [Image N] 标记后缀（投影折入
    // Timeline 文本，遵循「折叠期字符串不随切换重排」的既有边界）
    'timeline.image_offloaded': [' · 已卸载', ' · offloaded'],
    // slash 命令（registry）
    'cmd.exit.desc': ['退出 dsh-build TUI（等价 Ctrl+Q ×2）', 'Quit the dsh-build TUI (same as Ctrl+Q ×2)'],
    'cmd.exit.cancelled': [
        '已取消退出。10 秒内再执行一次 /quit 或 Ctrl+Q ×2 将放弃以下内容。{items}',
        'Stayed open. Repeat /quit or Ctrl+Q twice within 10s to discard the following. {items}',
    ],
    'cmd.exit.turn': ['进行中的回合', 'active turn'],
    'cmd.exit.queue': ['待发消息或上下文', 'pending messages or context'],
    'cmd.exit.draft': ['草稿', 'draft'],
    'cmd.exit.shell': ['Shell', 'shell'],
    'cmd.exit.form': ['未提交的回答或编辑', 'unfinished answer or edit'],
    'cmd.exit.shell_result': ['Shell 结果尚未领取', 'unclaimed Shell result'],
    'cmd.exit.pending': ['正在提交', 'submission in progress'],
    'cmd.exit.unknown': ['提交结果未知', 'submission outcome unknown'],
    'cmd.exit.request': ['待处理的请求', 'unresolved request'],
    'cmd.exit.job': ['运行中的作业', 'active job'],
    'cmd.exit.unreadable': ['无法核实待处理内容', 'could not verify pending work'],
    'cmd.exit.terminal': ['用户终端', 'user terminal'],
    'cmd.fullscreen.desc': ['将终端切换为 Fullscreen 时间线', 'Switch the terminal to the Fullscreen timeline'],
    'cmd.fullscreen.done': ['已切换到 Fullscreen', 'Switched to Fullscreen'],
    'cmd.minimal.desc': ['将终端切换为 Minimal 原生回滚', 'Switch the terminal to Minimal native scrollback'],
    'cmd.minimal.done': ['已切换到 Minimal', 'Switched to Minimal'],
    'cmd.expand.side': ['查看最近一次工具调用的详情', 'Read the latest tool call'],
    'cmd.expand.desc': ['完整重印最近一个已截断的 Minimal 历史块', 'Reprint the latest truncated Minimal block in full'],
    'cmd.reload.desc': ['将最新设置应用到当前会话', 'Apply the latest settings to this session'],
    'cmd.reload.pending': ['设置还在保存，完成后再执行 /reload', 'Wait for the settings save to finish, then run /reload again'],
    'cmd.reload.failed': ['未能读取设置：{reason}', 'Could not load settings: {reason}'],
    'cmd.reload.updated': ['已更新当前会话设置', 'Updated settings for this session'],
    'cmd.reload.current': ['已是最新设置', 'Settings are up to date'],
    'cmd.reload.usage': ['用法：/reload', 'Usage: /reload'],
    'cmd.display.desc': ['选择要显示的内容', 'Choose what to display'],
    'cmd.statusline.desc': ['选择要显示的状态行条目', 'Choose what to show in the status bar'],
    'cmd.usage.desc': ['查看会话统计、Token 用量与上下文（只读，Esc 关闭）', 'View session stats, token usage and context (read-only; Esc closes)'],
    'cmd.usage.unavailable': ['用量面板暂不可用', 'Usage panel is unavailable'],
    'cmd.fork.desc': ['创建分支；文本预填草稿，不发送', 'Fork; text becomes an unsent draft'],
    'cmd.fork.creating': ['正在创建并进入子分支…', 'Creating and entering the child branch…'],
    'cmd.fork.unavailable': ['fork 服务不可用', 'fork service unavailable'],
    // fork 子会话首提示词 ghost（Grok 形态 =
    // directive 自动发送 pending_first_prompt；dsh 以可编辑 dim ghost 预填，
    // 不自动发送 —— 零 provider 默认的 deliberate deviation）
    'fork.ghost.continue': ['继续自 回合 {n}', 'Continue from turn {n}'],
    'cmd.rewind.desc': ['在指定 turn 边界创建子分支并原地进入（rewind picker）', 'Fork a child branch at a turn boundary and enter it in place (rewind picker)'],
    'cmd.undo.desc': ['回退到指定 turn 边界（rewind picker 别名）', 'Rewind to a turn boundary (alias of /rewind)'],
    'cmd.jump.desc': ['打开回合跳转列表（↑↓ 预览，Enter 跳转，Esc 取消）', 'Open the turn list (↑↓ preview, Enter jump, Esc cancel)'],
    'cmd.jump.usage': ['用法：/jump（不接受回合号）', 'Usage: /jump (no turn number)'],
    'cmd.timeline.desc': ['显示／隐藏回合导航刻度', 'Show/hide turn navigation ticks'],
    'cmd.timeline.usage': ['用法：/timeline', 'Usage: /timeline'],
    'cmd.timeline.unavailable': ['时间线设置暂不可用（配置服务未就绪）', 'Timeline setting unavailable (config service not ready)'],
    'cmd.timeline.failed': ['无法保存时间线设置', 'Could not save the timeline setting'],
    'cmd.timeline.overridden': ['已写入用户层，但当前项目/会话层设置覆盖了它', 'Saved to the user layer, but a project/session override wins'],
    'cmd.model.desc': ['选择模型和推理档位', 'Choose a model and reasoning effort'],
    'cmd.aux-model.desc': ['配置共用辅助模型和四类任务', 'Configure the shared model and four auxiliary tasks'],
    'cmd.model.usage': ['用法：/model <模型名> [推理档位]', 'Usage: /model <name> [effort]'],
    'cmd.effort.desc': ['调整当前模型的推理档位', 'Adjust the current model’s reasoning effort'],
    'cmd.effort.usage': ['用法：/effort <推理档位>', 'Usage: /effort <level>'],
    // 用户级思考默认展开态（on=展开 / off=收起，
    // 标题始终可见；不是隐藏 Thinking 的 visibility 开关）。
    'timeline.file': ['文件', 'File'],
    'cmd.builtin.goal': ['设置或查看长期任务目标', 'Set or view a long-running task goal'],
    'cmd.builtin.plan': ['计划模式发任务；无参切换', 'Send task in plan mode; bare toggles'],
    'cmd.builtin.feedback': ['发送关于当前会话的反馈', 'Send feedback about this session'],
    'cmd.builtin.compact': ['压缩以上对话内容', 'Compact older conversation history'],
    'cmd.builtin.permission': ['选择权限预设', 'Choose a permission preset'],
    'cmd.builtin.export': ['将当前会话内容导出为 ZIP', 'Export the current session as a ZIP'],
    'cmd.plan.input': ['[任务或 off]', '[message or off]'],
    'cmd.plan.unavailable': ['当前会话无法读取计划模式状态', 'Plan mode state is unavailable for this session'],
    'cmd.plan.off_attachments': ['退出计划模式时请移除附件', 'Remove attachments before leaving plan mode'],
    'cmd.plan.entering': ['将在下一步进入计划模式', 'Entering plan mode at the next step'],
    'cmd.plan.leaving': ['将在下一步退出计划模式', 'Leaving plan mode at the next step'],
    'cmd.plan.entry_cancelled': ['已取消进入计划模式', 'Plan mode entry cancelled'],
    'cmd.plan.exit_cancelled': ['已取消退出，计划模式保持开启', 'Plan mode exit cancelled'],
    'cmd.plan.on': ['已开启计划模式', 'Plan mode on'],
    'cmd.plan.off': ['已退出计划模式', 'Plan mode off'],
    'cmd.thinking.desc': ['切换思考内容默认展开或收起（用户全局）', 'Set thinking expansion (user-level, persists across sessions; on expand / off collapse)'],
    'cmd.thinking.usage': ['用法：/thinking on|off（当前：{state}）', 'Usage: /thinking on|off (current: {state})'],
    'cmd.thinking.invalid': ['用法：/thinking on|off（on = 展开，off = 收起）', 'Usage: /thinking on|off (on = expand, off = collapse)'],
    'cmd.thinking.on': ['思考已展开（用户级设置，当前与后续内容即时生效）', 'Thinking expanded (user-level setting applied to current and future content)'],
    'cmd.thinking.off': ['思考已收起（用户级设置，当前与后续内容即时生效）', 'Thinking collapsed (user-level setting applied to current and future content)'],
    'cmd.thinking.failed': ['思考设置保存失败；本次是否写入无法确认', 'Saving the thinking setting failed; whether this attempt was written cannot be confirmed'],
    'cmd.thinking.refresh_failed': ['思考设置已保存，但界面刷新失败', 'The thinking setting was saved, but the UI could not be refreshed'],
    'cmd.thinking.read_failed': ['无法读取思考设置，未写入', 'Could not read the thinking setting; nothing was written'],
    'cmd.thinking.unconfirmed': ['无法确认思考设置是否写入；当前界面可能不是最新值，请稍后重试', 'Could not confirm whether the thinking setting was written; the UI may not be up to date, please retry later'],
    'cmd.thinking.write_error_unattributed': ['保存过程报错；本次是否写入无法确认', 'The save reported an error; whether this attempt was written cannot be confirmed'],
    'cmd.thinking.write_pending': ['宿主写入仍未结束；完成前不能再次修改', 'The host write is still pending; it cannot be changed again until it completes'],
    'cmd.thinking.superseded': ['该思考设置写入已被更新的命令取代', 'A newer thinking command superseded this write'],
    'cmd.thinking.conflict': ['设置修订冲突，本次未写入；请稍后重试', 'Settings revision conflict; this change was not written, please retry later'],
    'cmd.thinking.unavailable': ['思考设置暂不可用（配置服务未就绪）', 'Thinking setting unavailable (config service not ready)'],
    'cmd.thinking.busy': ['思考设置正在保存，请稍候再试', 'The thinking setting is still saving; please wait'],
    'cmd.thinking.state.auto': ['跟随既有默认（流式展开，完成后自动收起）', 'Existing default (expanded while streaming, auto-collapsed when settled)'],
    'cmd.thinking.state.expanded': ['展开', 'expanded'],
    'cmd.thinking.state.collapsed': ['收起', 'collapsed'],
    // 参数占位符只翻译提示文字，命令名与关键字语法保持不变。
    'cmd.fork.hint': ['[指令]', '[directive]'],
    'cmd.model.hint': ['<模型名> [推理档位]', '<name> [effort]'],
    'cmd.effort.hint': ['[推理档位]', '[level]'],
    'cmd.rename.hint': ['<标题>', '<title>'],
    'cmd.steer.hint': ['<文本>', '<text>'],
    'cmd.queue.desc': ['查看全文、编辑、撤回或插话发送尚未开始的排队消息', 'Open the submission queue to view, edit, withdraw or steer entries that have not started'],
    'cmd.todo.desc': ['查看当前待办清单（筛选、隐藏已完成、查看全文）', 'Open the current todo list (filter, hide completed, read full text)'],
    // an empty queue is reported inline instead of opening an empty panel.
    'cmd.queue.empty': ['当前没有排队消息', 'No queued messages right now'],
    'cmd.rename.desc': ['修改当前会话标题', 'Rename the current session'],
    'cmd.rename.usage': ['用法 /rename <标题>', 'Usage /rename <title>'],
    'cmd.rename.done': ['标题已改为「{title}」', 'Renamed to “{title}”'],
    'team.usage': ['输入 /team 打开工作台，在成员页按 m 预览开关', 'Open /team and press m on Members to review the change'],
    'team.missing': ['未提供 agent-team.defaultEnabled', 'agent-team.defaultEnabled unavailable'],
    'team.interrupt_requested': ['已请求打断回合', 'Interrupt turn requested'],
    'team.job_stop_requested': ['已请求终止作业', 'Job stop requested'],
    'cmd.tasks.desc': ['查看成员、共享任务和后台作业', 'View members, shared tasks, and background jobs'],
    'cmd.copy.desc': ['复制最近一条助手回复（/copy <N> 复制第 N 回合全文）', 'Copy the latest Assistant reply (/copy <N> copies turn N in full)'],
    'cmd.copy.usage': ['用法：/copy [N]（N = 回合号；无参复制最近的助手回复）', 'Usage: /copy [N] (N = turn number; no argument copies the latest Assistant reply)'],
    'cmd.steer.desc': ['插话发送文本，在当前回合的下一步生效', "Explicitly deliver text to the running turn's next step"],
    'cmd.steer.usage': ['用法：/steer <text>', 'Usage: /steer <text>'],
    'cmd.workspace.desc': ['查看工作区归属、编辑目录或在所选工作区新建会话', 'Inspect workspace membership, edit directories or start a session'],
    'cmd.resume.desc': ['恢复历史会话：打开会话选择器（空闲且无待处理输入时可用）', 'Resume a session: open the session picker (available when idle with no pending input)'],
    // transcript 全量转写逃逸面（Minimal；Grok 形态是
    //  悬停，dsh 以 print-once + 回滚提示等价实现）
    'cmd.transcript.desc': ['全量转写当前会话到终端（Minimal 下打印；Fullscreen 请用时间线）', 'Print the full session transcript to the terminal (Minimal; use the timeline in Fullscreen)'],
    'cmd.transcript.done': ['已请求全量转写', 'Transcript requested'],
    'cmd.transcript.unavailable': ['transcript 面不可用', 'Transcript surface unavailable'],
    // doctor 终端能力 + 配置诊断只读报告
    'settings.field.presentEnabled': ['展示交付文件', 'Show deliverables'],
    'settings.present_on': ['开启', 'On'],
    'settings.present_off': ['关闭', 'Off'],
    'cmd.mcp.desc': ['诊断并复测 MCP 连接', 'Diagnose and test MCP connections'],
    'orca.file.invalid': ['文件路径无效。', 'Invalid file path.'],
    'diff.empty': ['没有变更。', 'No changes.'],
    'diff.noGit': ['当前目录不在 Git 仓库内，无法显示当前差异。', 'This directory is outside Git. Current Git changes are unavailable.'],
    'diff.failed': ['无法读取 Git 变更。', 'Could not read Git changes.'],
    'cmd.diff.desc': ['在 Orca 中聚焦 Diff，非 Git 目录打开原文件', 'Focus the diff in Orca, or the original file outside Git'],
    'cmd.diff.usage': ['用法：/diff [路径] [--staged]', 'Usage: /diff [path] [--staged]'],
    'orca.file.opened': ['已在 Orca 中打开 {path}', 'Opened {path} in Orca'],
    'cmd.diff.done': ['已在 Orca 中打开 {path} 的变更', 'Opened the diff for {path} in Orca'],
    'orca.file.context': ['请在 Orca 终端中运行此命令。', 'Run this command inside Orca.'],
    'orca.file.root': ['无法确认工作树，请检查当前目录和 Git。', 'Cannot identify the worktree. Check the current directory and Git.'],
    'orca.file.unverified': ['无法确认本机 Orca 工作区，请在已注册的本地工作区中重试。', 'Cannot verify the local Orca workspace. Retry in a registered local workspace.'],
    'orca.file.outside': ['不在当前 Orca 工作树内（Orca 面板仅支持当前工作树内文件）：{path}', 'Outside the current Orca worktree (Orca panels only open files inside the current worktree): {path}'],
    'orca.file.notFile': ['该路径不是文件：{path}', 'Not a file: {path}'],
    'orca.file.missing': ['找不到文件：{path}', 'File not found: {path}'],
    'orca.file.access': ['无法访问路径：{path}', 'Cannot access path: {path}'],
    'orca.file.cli': ['找不到 {cmd}，请检查 ORCA_CLI_COMMAND 和 PATH。', 'Cannot find {cmd}. Check ORCA_CLI_COMMAND and PATH.'],
    'orca.file.timeout': ['Orca 在 5 秒内未响应，请检查连接后重试。', 'Orca timed out after 5 seconds. Check the connection and retry.'],
    'orca.file.cancelled': ['已取消 Orca 命令。', 'Orca command cancelled.'],
    'orca.file.failed': ['Orca 命令失败：{detail}', 'Orca command failed: {detail}'],
    'cmd.doctor.desc': ['查看可处理的问题、宿主配置和终端状态', 'Check actionable issues, profile configuration and terminal status'],
    // 权限（包装面；en 取官方英文名）
    'perm.label.read_only': ['只读', 'Read only'],
    'perm.label.workspace_write': ['工作区读写', 'Workspace write'],
    'perm.label.danger_full_access': ['完全访问', 'Danger full access'],
    'perm.label.custom': ['自定义', 'Custom'],
    // `auto` 是宿主 autoAdmit
    // 集成（experimental per-call），独立文案——绝不呈现为「始终批准」。
    'perm.label.auto': ['自动审查', 'Auto review'],
    'perm.applied.labeled': ['已切换到 {label}（{value}）', 'Switched to {label}'],
    'perm.applied.plain': ['已切换到 {value}', 'Switched to {value}'],
    // scope / 配置反馈
    'scope.session': ['当前会话', 'This session'],
    'scope.project': ['当前项目', 'This project'],
    'scope.user': ['用户默认', 'User defaults'],
    'cfg.expired.display': ['显示配置已过期（会话已切换），未保存', 'Display config stale (session switched); not saved'],
    'cfg.not_saved': ['无法确认设置已写入「{scope}」', 'Could not confirm the setting was saved to {scope}'],
    'display.preset.default': ['默认', 'Default'],
    'display.preset.verbose': ['详细', 'Detailed'],
    'display.preset.debug': ['调试', 'Debug'],
    'display.preset.custom': ['自定义', 'Custom'],
    'cfg.saved.display': ['已保存到{scope}：显示设置（{preset}）', 'Saved display settings ({preset}) to {scope}'],
    'cfg.failed.display': ['显示配置保存失败：{error}', 'Failed to save display config: {error}'],
    'cfg.expired.status': ['状态行配置已过期（会话已切换），未保存', 'Status bar config stale (session switched); not saved'],
    'cfg.saved.status': ['已保存到{scope}：状态行', 'Saved status bar to {scope}'],
    'cfg.failed.status': ['状态行配置保存失败：{error}', 'Failed to save status bar config: {error}'],
    'lang.section': ['语言', 'Language'],
    'lang.opt.system': ['跟随系统', 'System'],
    'lang.opt.zh': ['中文', 'Chinese'],
    'lang.opt.en': ['English', 'English'],
    'lang.saved': ['已保存到{scope}：语言（{label}）', 'Saved language ({label}) to {scope}'],
    'lang.expired': ['语言设置已过期（会话已切换），未保存', 'Language setting stale (session switched); not saved'],
    // display 启动模式行
    'startup.label.fullscreen': ['全屏', 'Fullscreen'],
    'startup.label.minimal': ['极简', 'Minimal'],
    'startup.label.remember': ['记住本次运行的选择', 'Remember during this run'],
    'cfg.saved.startupMode': ['已保存到{scope}：启动界面（{label}）', 'Saved startup interface ({label}) to {scope}'],
    // 进程内切换语义（supersede）——「Enter 恢复」
    // 旧文案残留改「Enter 切换」，与 Rust `resume.footer` 键位披露一致。
    'resume.prompt': ['选择要恢复的会话（Enter 切换；Esc 取消）', 'Pick a session to switch to (Enter switch; Esc cancel)'],
    // 会话内切换（resume-existing）反馈
    'resume.already_current': ['目标即当前会话，无需切换', 'That is already the current session'],
    'resume.target_live': ['目标会话正被占用，无法切换', 'Target session is live elsewhere; switch refused'],
    'resume.target_missing': ['会话 {id} 不在持久化存储中，无法切换', 'Session {id} is not in the persistence store; switch refused'],
    'resume.switching': ['正在切换会话…', 'Switching session…'],
    'resume.switched': ['已切换到会话 {id}', 'Switched to session {id}'],
    'resume.switched_new': ['已打开新会话', 'Opened a new session'],
    'resume.rolled_back': ['会话切换失败，已回到原会话', 'Session switch failed; returned to the original session'],
    'resume.crashed': ['会话切换失败：请查看日志', 'Session switch failed; see the log'],
    // 输入所有权握手 —— 提交在冻结期越过锁
    //    控制到达（残留往返窗口）时的 fail-closed 可见恢复
    'input.retained': [
        '正在切换会话，输入未发送 — 原文已保留，稍后可恢复',
        'Session switch in progress, input not sent — the original is retained for recovery',
    ],
    'resume.missing_id': [
        '会话选择器没有给出会话 id（旧二进制或畸形载荷）：已拒绝，未创建任何会话',
        'The session picker sent no session id (stale binary or malformed payload): refused, nothing created',
    ],
    'resume.archived': ['已归档会话 {id}', 'Session {id} archived'],
    'delete.warning': [
        '请核对未交内容或进行中的工作（{items}）',
        'Check unsent content or work in progress ({items})',
    ],
    'delete.changed': ['未交内容或工作状态已变化，请重新确认。', 'Unsent content or activity changed. Review it again.'],
    'delete.unavailable': ['无法核实会话存储的删除能力或删除服务不可用。', 'Cannot verify deletion support or reach the deletion service.'],
    'delete.origin': ['创建者仍在，不能单独删除此子代理。', 'The creator still exists. This subagent can only be deleted with its creator.'],
    'delete.unsupported': [
        '当前会话存储不支持永久删除。JSONL 支持，SQLite 会话存储不支持。搜索索引类型与此无关。仍可使用归档。',
        'This session store cannot delete history. JSONL supports deletion, SQLite session storage does not. The search index makes no difference. Archive is still available.',
    ],
    'delete.success': ['宿主确认已永久删除 {count} 条会话。', 'The host confirmed permanent deletion of {count} session(s).'],
    'delete.failed': ['永久删除失败。', 'Permanent deletion failed.'],
    'delete.timeout': [
        '删除失败，释放超时。停止和释放可能仍在进行，请刷新核对。',
        'Deletion failed. Release timed out. Stopping and releasing may still be in progress. Refresh to check.',
    ],
    'delete.partial': [
        '删除未完成。返回的 ID 可能包含整组会话，请刷新核对。',
        'Deletion was incomplete. The reported IDs may include the entire group. Refresh to check.',
    ],
    'delete.waiting': ['尚未收到回执，结果未知。', 'No receipt yet. The outcome is unknown.'],
    'delete.unknown': ['未收到有效回执，结果未知。请刷新核对，不会自动重发。', 'No valid receipt. Outcome unknown. Refresh to check. No automatic retry.'],
    'delete.reading': ['正在刷新会话列表…', 'Refreshing sessions…'],
    'delete.check.deleted': ['已收到删除通知  {id}', 'Deletion confirmed  {id}'],
    'delete.check.unchecked': ['待核对，状态未知  {id}', 'Unverified  {id}'],
    'delete.check.present': ['刷新时仍在  {id}', 'Present on refresh  {id}'],
    'delete.check.absent': ['刷新时未找到  {id}', 'Absent on refresh  {id}'],
    'resume.archive_unavailable': [
        '归档不可用：当前组合未启用 workspace 服务',
        'Archive unavailable: the workspace service is not composed',
    ],
    'resume.state_unreadable': [
        '无法读取会话 {id} 的状态，操作已取消',
        'Cannot read session {id}. Action cancelled.',
    ],
    'resume.archive_refused_draft': [
        '草稿不能归档，请先开始一轮对话',
        'Start a turn before archiving this draft.',
    ],
    // 用户改定：当前会话回到候选列表，但归档目标仍不含它 ——
    // Rust 侧本地拒绝，这里是迟到/旧二进制请求的同一句守卫。
    'resume.archive_refused_current': [
        '当前会话不能归档：先切换到别的会话',
        'The current session cannot be archived: switch to another session first',
    ],
    'resume.archive_failed': ['归档失败：{error}', 'Archive failed: {error}'],
    // archive-reversibility change：恢复 / 置顶三动作
    // 活跃拒绝按宿主报告的活动类别列出（turn/job/subagent/schedule）；不做
    // stopActivity。恢复不带回 pin（归档同一次持久写丢 pin），
    // 属宿主合同，如实呈现不做补偿。
    'resume.archive_active': [
        '会话仍在运行（{kinds}）：归档被拒绝，未写入任何状态；可等待结束后再归档',
        'The session is still active ({kinds}): archive refused, nothing written; wait for it to finish and retry',
    ],
    'resume.unarchived': ['已恢复会话 {id}', 'Session {id} restored'],
    'resume.unarchive_unavailable': [
        '恢复不可用：当前组合未启用 workspace 服务',
        'Restore unavailable: the workspace service is not composed',
    ],
    'resume.unarchive_failed': ['恢复失败：{error}', 'Restore failed: {error}'],
    'resume.pinned': ['已置顶会话 {id}', 'Session {id} pinned'],
    'resume.unpinned': ['已取消置顶会话 {id}', 'Session {id} unpinned'],
    'resume.pin_unavailable': [
        '置顶不可用：当前组合未启用 workspace 服务',
        'Pin unavailable: the workspace service is not composed',
    ],
    'resume.pin_refused_archived': [
        '会话 {id} 已归档，置顶被拒绝（归档与置顶互斥）：先恢复再置顶',
        'Session {id} is archived; pin refused (pinning and archival are mutually exclusive): restore it first',
    ],
    'resume.pin_failed': ['置顶失败：{error}', 'Pin failed: {error}'],
    'resume.unpin_unavailable': [
        '取消置顶不可用：当前组合未启用 workspace 服务',
        'Unpin unavailable: the workspace service is not composed',
    ],
    'resume.unpin_failed': ['取消置顶失败：{error}', 'Unpin failed: {error}'],
    'resume.stale_refused': [
        '操作已过期：面板已刷新，未修改任何状态',
        'That action is stale: the panel was refreshed; nothing was changed',
    ],
    'new.already_empty': ['当前已是空白会话，无需新建', 'This session is already empty.'],
    'cmd.new.desc': [
        '开始新对话，保留原会话记录',
        'Start a new conversation and keep the previous session',
    ],
    // 会话启动行为（claim/new）：面板枚举行 + 反馈。
    'sessionStartup.label.claim': ['继续草稿', 'Resume draft'],
    'sessionStartup.label.new': ['每次新建会话', 'New session each start'],
    'cmd.settings.desc': ['打开设置', 'Open settings'],
    "settings.field.theme": ["界面主题", "Theme"],
    "theme.label.catppuccin": ["Catppuccin", "Catppuccin"],
    "theme.label.default-dark": ["深色", "Dark"],
    "theme.label.gruvbox": ["Gruvbox", "Gruvbox"],
    "theme.label.nord": ["Nord", "Nord"],
    "theme.label.tokyo-night": ["Tokyo Night", "Tokyo Night"],
    "theme.label.solarized": ["Solarized", "Solarized"],
    "theme.label.terminal": ["跟随终端", "Terminal"],
    'settings.field.language': ['界面语言', 'Interface language'],
    'settings.unconfirmed': ['保存结果待确认', 'Save is unconfirmed'],
    'settings.next_launch': ['下次启动生效', 'Takes effect next time DSH starts'],
    'settings.field.startupMode': ['启动界面', 'Startup interface'],
    'settings.field.sessionStartup': ['会话启动方式', 'Session startup'],
    // 后台任务输出通知节流档（面板枚举行）。
    'settings.field.jobOutputThrottle': ['后台输出提示', 'Background output notices'],
    'jobOutputThrottle.label.off': ['关闭', 'Off'],
    'jobOutputThrottle.label.1s': ['每 1 秒汇总', 'Group every 1 second'],
    'jobOutputThrottle.label.3s': ['每 3 秒汇总', 'Group every 3 seconds'],
    'jobOutputThrottle.label.10s': ['每 10 秒汇总', 'Group every 10 seconds'],
    'settings.unconfirmed_scope': ['{scope}保存结果待确认', '{scope}: save is unconfirmed'],
    'settings.unconfirmed_scope_reason': ['{scope}保存结果待确认（{reason}）', '{scope}: save is unconfirmed ({reason})'],
    'settings.conflict_scope': ['{scope}已在别处更改，请查看最新值后重试', '{scope}: settings changed elsewhere'],
    'settings.unconfirmed_short': ['保存待确认（{reason}）', 'Save is unconfirmed ({reason})'],
    'settings.failed_short': ['保存失败：{reason}', 'Save failed: {reason}'],
    'settings.partial_short': ['部分设置已保存。{reason}', 'Partly saved. {reason}'],
    'settings.partial_unconfirmed_short': ['部分已保存，余项待确认{detail}', 'Part saved. Unconfirmed{detail}'],
    'settings.failed_scope': ['{scope}保存失败：{error}', '{scope}: save failed: {error}'],
    'settings.invalid_value': ['值不受支持', 'Unsupported value'],
    'settings.saved_scope': ['已保存 · {scope}', 'Saved · {scope}'],
    'settings.saved': ['已保存到{scope}：{field}', 'Saved {field} to {scope}'],
    'settings.failed': ['设置保存失败：{error}', 'Saving the setting failed: {error}'],
    'settings.expired': ['设置面板已刷新，本次编辑未生效', 'The settings panel refreshed; that edit was not applied'],
    'settings.noop': ['该值未变化或不受支持，未写入', 'No change or unsupported value; nothing written'],
    // （2-，0.2.0 hot-commit 语义）+ （双归因）：写入拦
    // 截分两档 —— ①插件本地 normalize 白名单拒收（值根本不落盘）→「值不受
    // 支持」；②宿主全 schema 重解析丢弃（hot-commit 引用保持原值，写后在被
    // 写 scope 层回读判定）→「无效值被忽略（宿主校验拦截，原值保留）」；
    // ③宿主 revision 守卫拒绝（SETTINGS_CONFLICT，update 传 expectedRevision
    // 后生产可达）→「修订冲突」措辞。②③都重推面板。
    'settings.unsupported': [
        '{field}：值不受支持，未写入',
        '{field}: unsupported value; nothing written',
    ],
    'settings.invalid_ignored': [
        '无效值被忽略（宿主校验拦截，原值保留）：{field}',
        'Invalid value ignored (rejected by host validation; previous value kept): {field}',
    ],
    'settings.apply_failed': ['来源会话应用设置失败：{reason}', 'Could not apply settings to the source session: {reason}'],
    'settings.refresh_failed': ['面板刷新失败：{reason}', 'Could not refresh the panel: {reason}'],
    'settings.source_closed': ['来源会话已关闭或切换，请重新打开设置', 'The source session closed or changed. Reopen settings.'],
    'settings.conflict': [
        '设置已在别处更改，请查看最新值后重试',
        'Settings changed elsewhere. Review the latest values and try again.',
    ],
    'resume.search.unavailable': ['全文不可用 · 仅查标题和 ID', 'Full text off · titles and IDs only'],
    'resume.search.failed': ['全文搜索失败 · 仍可查标题和 ID', 'Search failed · titles and IDs work'],
    'resume.search.interrupted': ['检索中断 · 未收到结束标记', 'Interrupted · no final response'],
    'resume.search.indexing': ['索引未齐 · 建立中', 'Indexing · partial results'],
    'resume.search.gap': ['索引有缺口 · 部分历史未收录', 'Some history is not indexed'],
    'resume.search.indexFailed': ['索引建立失败 · 结果可能不全', 'Index failed · results incomplete'],
    'resume.search.unknown': ['索引覆盖未知', 'Index coverage unknown'],
    // login /logout 命令面与登录列表反馈（尝试/结算文案随下一片
    //  Rust 模态进 Rust 表；本片只收 TS 拥有的命令/列表/降级文案）
    'cmd.login.desc': ['登录模型 provider：打开登录列表（/login <provider> 直达）', 'Sign in to a model provider: open the login list (/login <provider> for direct entry)'],
    'cmd.logout.desc': ['登出模型 provider：打开登出列表', 'Sign out of a model provider: open the sign-out list'],
    // 5c：未知参数绝不回显 —— 文案不得含 {name} 之类的用户输入插值。
    'login.unknown': ['没有这个名字的登录目标；用 /login 查看完整列表', 'No login target by that name; use /login for the full list'],
    'login.list.empty': ['当前没有可登录的目标', 'There are no login targets'],
    'login.unavailable': ['登录面不可用：当前组合未启用 authorization 服务', 'Login surface unavailable: the authorization service is not enabled in this profile'],
    'login.unsupported': ['该登录入口尚未接线；请用 /login 打开列表选择目标', 'This sign-in entry is not wired yet; open /login and pick a target'],
    // flow 行 begin 前复验行资格，可确证的过期即拒——不发
    // flow、不写孤儿 record；文案要求重开列表，不归因外部修改、不说失败色。
    'login.list.stale': [
        '登录列表已过期：该行的登录条件已变化，请重新打开 /login',
        'The login list is stale: this row no longer qualifies; reopen /login',
    ],
    // 一次登录尝试的结算与迟到写入文案（TS 拥有最终措辞，随
    //  login_attempt 的 settled 帧与 command_result 下发；措辞纪律见接口
    //  合同 §3 —— 成功只说「该凭据已写入」不说「你已登录」，取消绝不出现
    //  「已取消，未写入」，迟到写入不归因）
    'login.settled.authorized': ['该凭据已写入', 'The credential was written'],
    'login.cancelled.plain': ['已取消', 'Cancelled'],
    'login.cancelled.written': [
        '已取消，但该凭据仍被写入了；可用 /logout 删除',
        'Cancelled, but the credential was still written; use /logout to remove it',
    ],
    'login.settled.failed': ['登录尝试失败：{message}', 'Sign-in attempt failed: {message}'],
    'login.record.changed_after': ['该凭据在本次尝试之后又发生了变化', 'The credential changed again after this attempt'],
    'login.record.deleted': ['该凭据已被删除', 'The credential was deleted'],
    // key 臂（reference 行的「secret prompt → 只写引用」路径）与
    //  原生映射行的停用诊断。措辞纪律同合同 §3：写入成功只说「引用已写入」
    //  （点引用名），不推断路由可用性、不说「你已登录」；env/只读来源如实
    //  回报不谎称成功；停用诊断必须点名失败的行/字段。
    'login.ref.prompt': ['输入 API key（将写入凭据引用 {ref}）', 'Enter the API key to store in credential reference {ref}'],
    'login.ref.written': ['已写入凭据引用 {ref}', 'Credential reference {ref} was written'],
    'login.ref.env': [
        '凭据引用 {ref} 来自启动环境，这里不能写入；请在启动环境中更新它',
        'Credential reference {ref} comes from the startup environment and cannot be written here; update it in the startup environment',
    ],
    'login.ref.not_writable': [
        '凭据引用 {ref} 的当前来源不可写，未能写入',
        'The current source of credential reference {ref} is read-only; nothing was written',
    ],
    'login.ref.unresolved': [
        '无法解析该行要写入的凭据引用；请重开 /login 后重试',
        'Could not resolve the credential reference for this row; reopen /login and retry',
    ],
    'login.ref.set_failed': ['写入凭据引用 {ref} 失败：{message}', 'Writing credential reference {ref} failed: {message}'],
    'login.ref.unconfirmed': [
        '写入已提交，但无法确认凭据引用 {ref} 的当前状态',
        'The write was submitted, but the current state of credential reference {ref} could not be confirmed',
    ],
    'login.native.check_failed': [
        '登录行 {row} 已停用：宿主字段核对失败（{fields}）',
        'Login row {row} disabled: host field checks failed ({fields})',
    ],
    'login.native.ref_invalid': [
        '登录行 {row} 已停用：凭据引用名须为合法环境变量名，不能含空白或其它非法字符；未改投默认引用',
        'Login row {row} disabled: the credential reference must be a valid environment variable name without whitespace or invalid characters; no default reference was substituted',
    ],
    'login.autoenable.marker_blocked': [
        '未更改启用记录：login 段含你自写的键 {keys}，宿主写入不能保证保留它们',
        'The enablement record was not changed: the login section contains your custom keys {keys}, which the host write cannot safely preserve',
    ],
    // 官方 ns 的 credential-ref 叶子数量是独立计数核对——
    // 可证 ≠1 即停用（生效值在场也绕不过），诊断点名实测叶子数量。
    'login.native.ref_leaves': [
        '登录行 {row} 已停用：凭据引用（ref）应恰好一个，实测 {count} 个',
        'Login row {row} disabled: exactly one credential reference (ref) expected, found {count}',
    ],
    // key 臂在 answer 之后、set 之前重核写入目标——失败
    // → 零写入并如实呈现（不报「已写入」），点名 prompt 时的原目标，请用户
    // 重开列表重答。
    'login.ref.recheck_failed': [
        '该行的凭据引用在输入期间已变化（原目标：{ref}），本次未写入；请重新打开 /login 重试',
        'The credential reference for this row changed while the input was pending (previous target: {ref}); nothing was written — reopen /login and retry',
    ],
    // （审计，合同）：引用已配置（有效）时 /login 不发题、
    // 不写引用——只给中性现状反馈（不谎称做了任何操作）；要更换凭据，先
    // /logout 删除再重新登录。
    'login.ref.exists': [
        '凭据引用 {ref} 已存在，本次未做任何更改；如需更换，请先 /logout 删除再重新登录',
        'Credential reference {ref} already exists; nothing was changed — sign out with /logout first to replace it',
    ],
    // DeepSeek 账号臂（startSignIn 浏览器流 + 登出 signOut）。
    //  措辞纪律同接口合同 §3 与 Target：成功只陈述可确证事实（本机已存有账号
    //  凭据 + 原生路由可用），不说「你已登录」、不推断服务端状态；取消不阻止
    //  写入（绝不出现「未写入」）；expired 与用户取消可区分且不用错误色说
    //  「失败」；登出只说「本机已移除」，服务端吊销只说宿主在后台处理（重试
    //  是宿主政策），API key 保留、绝不声称清掉 key 通道。
    'login.account.initializing': ['正在发起 DeepSeek 登录…', 'Starting the DeepSeek sign-in…'],
    'login.account.browser': ['在浏览器中完成 DeepSeek 登录', 'Complete the DeepSeek sign-in in your browser'],
    'login.account.committing': ['正在写入账号凭据，请等待结果', 'Saving account credentials. Wait for the result.'],
    'login.account.commit_unconfirmed': ['凭据已开始提交，无法确认写入结果', 'Credential submission started. The save result could not be confirmed.'],
    'login.account.error.access-denied': ['浏览器已拒绝授权，请重新发起登录', 'The browser denied authorization. Start sign-in again.'],
    'login.account.error.loopback': ['本机回环回调不可用，请核对本机 HTTP 监听地址', 'The loopback callback is unavailable. Check the local HTTP listener address.'],
    'login.account.completing': ['正在完成登录…', 'Completing the sign-in…'],
    'login.account.succeeded': [
        '本机已存有 DeepSeek 账号凭据，deepseek-account 路由已可用',
        'The DeepSeek account credential is stored locally; the deepseek-account route is now available',
    ],
    'login.account.expired': ['本地等待登录超时，请重新发起登录', 'The local sign-in deadline expired. Start sign-in again.'],
    'login.account.failed': ['登录失败：{reason}', 'Sign-in failed: {reason}'],
    // 五错误码（SignInErrorCode）的渲染文案；expired 与用户取消（login.cancelled
    // .plain「已取消」）措辞可区分。`no-response` 是 0.2.1-rc.2 新增码
    // （fetch 未返回 Response，区别于返回错误状态/账号详情读取失败的 network）。
    'login.account.error.no-response': ['无响应', 'no response'],
    'login.account.error.network': ['网络错误', 'network error'],
    'login.account.error.protocol': ['协议错误', 'protocol error'],
    'login.account.error.expired': ['登录已过期', 'the sign-in expired'],
    'login.account.error.storage': ['本机存储错误', 'local storage error'],
    'logout.account.removed': [
        '已移除本机的 DeepSeek 账号凭据；服务端吊销由宿主在后台处理，API key 不受影响',
        'The local DeepSeek account credential was removed; the host revokes it on the server in the background, and API keys are unaffected',
    ],
    'logout.account.still_there': [
        '未能移除本机的 DeepSeek 账号凭据',
        'The local DeepSeek account credential could not be removed',
    ],
    'logout.account.unconfirmed': [
        '无法确认 DeepSeek 账号凭据的当前状态；未视为已登出',
        'The current state of the DeepSeek account credential could not be confirmed; not treated as signed out',
    ],
    'logout.account.failed': [
        '移除 DeepSeek 账号凭据失败：{message}',
        'Removing the DeepSeek account credential failed: {message}',
    ],
    // 登录成功自动启用（三笔写入四格半成功矩阵 + 撤销）。措辞纪律
    //  同接口合同 §3：只陈述可确证事实——全成说「已为你启用该路由」不说
    //  「你已登录」；半成功格逐格写明哪几笔落笔/没落笔，绝不报成完全成功或
    //  完全失败；撤销文案同款只说本机发生了什么。
    'login.autoenable.all_ok': ['该凭据已写入，已为你启用该路由', 'The credential was written; the route is now enabled for you'],
    'login.autoenable.record_unconfirmed': [
        '登录流程已结束，但未能确认该凭据已写入；未启用该路由，可重试 /login',
        'The sign-in flow finished, but the credential write could not be confirmed; the route was not enabled — retry via /login',
    ],
    // 基线读失败 → fail-closed 零自动写。措辞只陈述可确证
    // 事实（现在已配置）与保守动作（不自动启用），不猜「是否本次写入」。
    'login.autoenable.baseline_unknown': [
        '该凭据当前已配置，但无法确认此前的状态；为避免覆盖已有配置，未自动启用该路由',
        'The credential is configured now, but its prior state could not be confirmed; the route was not enabled automatically, to avoid overwriting an existing configuration',
    ],
    'login.autoenable.profile_failed': [
        '该凭据已写入，但启用该路由未成功；可稍后从 /login 列表重试',
        'The credential was written, but enabling the route did not succeed; retry from the /login list later',
    ],
    'login.autoenable.marker_failed': [
        '该凭据已写入并已启用该路由；但启用记录写入失败，/logout 不会自动回收该路由配置',
        'The credential was written and the route is enabled; the enablement marker failed to write, so /logout will not reclaim this profile',
    ],
    'login.autoenable.revoked': [
        '已撤销自动启用：该路由配置与启用记录已移除',
        'Auto-enable revoked: the route profile and its enablement marker were removed',
    ],
    'login.autoenable.revoke_profile_failed': [
        '已清除启用记录，但该路由配置移除失败；该配置被保留',
        'The enablement marker was cleared, but removing the route profile failed; the profile was kept',
    ],
    // 撤销按归属证明分派，逐格如实——无标记（不是我们
    // 写的）零改动；被改写的保留用户修改只清标记；继承/组合层补位时不得称
    // 「已移除」。
    'login.autoenable.revoke_unowned': [
        '没有找到本工具写入的启用记录；该路由的配置未被改动',
        'No enablement marker written by this tool was found; the route configuration was left untouched',
    ],
    'login.autoenable.revoke_profile_kept': [
        '该路由配置在自动启用后被改写过，已保留你的修改；本工具的启用记录已清除',
        'The route profile was modified after auto-enable; your changes were kept and the enablement marker written by this tool was cleared',
    ],
    'login.autoenable.revoke_inherited': [
        '本层的自动启用覆盖已撤销，但继承/组合层仍提供该路由的配置或启用记录，路由可能仍在生效',
        'The auto-enable override was removed from this layer, but an inherited/composed layer still provides this route profile or enablement marker; the route may still be in effect',
    ],
    'login.autoenable.revoke_marker_failed': [
        '启用记录清除失败，/logout 不会自动回收该路由配置；可重试 /logout',
        'Clearing the enablement marker failed, so /logout will not reclaim this route profile; retry /logout',
    ],
    'login.autoenable.revoke_failed': [
        '撤销未完成：该路由配置与启用记录均未能移除；可重试',
        'Revocation incomplete: neither the route profile nor the enablement marker could be removed; retry',
    ],
    // 冲突重放前归属复检不过（标记在窗口里被撤）→ profile 那一笔零提交。
    'login.autoenable.revoke_ownership_lost': [
        '归属标记在操作期间已不在，已停止回收该路由配置',
        'The ownership marker was no longer present during the operation; reclaiming the route profile was stopped',
    ],
    // 冲突重放前的取证读失败（describe 抛错/ns 不可得）→ 对应
    // 那一笔零提交。「读不到」按未移除算，绝不满报 removed/成功。
    'login.autoenable.revoke_state_unconfirmed': [
        '回收期间无法读取该路由配置的归属与内容状态，本工具已停止回收；该配置未被本工具改动',
        'The ownership and content state of the route profile could not be read during reclaiming, so reclaiming was stopped; the profile was not changed by this tool',
    ],
    // （合同）：「已登录但未启用」行的只启用补写（零 seam
    //  begin、零 prompt）。措辞纪律：只陈述本机发生了什么——补写了启用配置、
    //  没有重新登录；已存在/读不到都如实说「未做任何更改」。
    'login.enableonly.done': [
        '已补写该路由的启用配置，路由已启用（未重新登录）',
        'The route enablement entry was backfilled; the route is enabled (no new sign-in)',
    ],
    'login.enableonly.exists': [
        '该路由已是启用状态，本次未做任何更改',
        'The route is already enabled; nothing was changed',
    ],
    'login.enableonly.failed': [
        '启用配置写入未成功，该路由仍未启用；可稍后从 /login 列表重试',
        'Writing the enablement entry did not succeed; the route is still not enabled — retry from the /login list later',
    ],
    'login.enableonly.unconfirmed': [
        '无法读取该路由的启用状态；为避免覆盖已有配置，本次未做任何更改',
        'The route enablement state could not be read; nothing was changed to avoid overwriting an existing configuration',
    ],
    'login.enableonly.marker_failed': [
        '已补写该路由的启用配置；但启用记录写入失败，/logout 不会自动回收该路由配置',
        'The route enablement entry was backfilled; the ownership marker failed to write, so /logout will not reclaim this profile',
    ],
    // logout 登出面（登出列表 + 三分支回收 + 引用四行来源矩阵）。
    //  措辞纪律同接口合同 与：唯一登出判据是操作后重新解析为空——只有
    //  事后确认为空才可称「已登出/已移除」；env/.env 来源不动且如实报出来源
    //  标识（describe().source，宿主不暴露路径）；{ref}/{source} 是引用名与
    //  层 id（describe 面明文可读，非密文），用户输入的第二个词任何文案都不
    //  回显。
    'logout.list.empty': ['当前没有已登录的目标', 'No signed-in targets right now'],
    'logout.list.title': ['登出', 'Sign out'],
    'logout.unavailable': [
        '登出面不可用：当前组合未启用凭据服务',
        'Sign-out surface unavailable: the credentials service is not enabled in this profile',
    ],
    'logout.target_gone': [
        '该登出目标当前已不存在；请重新打开 /logout 刷新列表',
        'That sign-out target no longer exists; reopen /logout to refresh the list',
    ],
    // 引用臂四行来源矩阵。
    'logout.ref.removed': [
        '已删除该凭据引用（{ref}）；该路由已登出',
        'The credential reference ({ref}) was removed; the route is signed out',
    ],
    'logout.ref.backfill': [
        '托管层中的该凭据引用已删除，但该凭据仍由其它来源提供（来源：{source}）；未视为已登出',
        'The managed credential reference was removed, but the credential is still provided by another source ({source}); not treated as signed out',
    ],
    'logout.ref.env': [
        '该凭据来自当前进程环境（来源：{source}），本工具不移除它；请在你自己的环境配置中删除',
        'The credential comes from the current process environment (source: {source}); it was not removed — delete it from your own environment configuration',
    ],
    'logout.ref.envfile': [
        '该凭据由 .env 文件提供（来源：{source}），本工具不移除它；请直接编辑对应文件',
        'The credential is provided by a .env file (source: {source}); it was not removed — edit that file directly',
    ],
    'logout.ref.external': [
        '该凭据由外部来源提供（来源：{source}），本工具不移除它',
        'The credential is provided by an external source ({source}); it was not removed',
    ],
    'logout.ref.not_configured': ['当前没有该凭据', 'There is no such credential'],
    'logout.ref.read_failed': ['无法读取该凭据的状态：{message}', 'Could not read the credential state: {message}'],
    'logout.ref.unset_failed': ['删除该凭据引用失败：{message}', 'Removing the credential reference failed: {message}'],
    'logout.ref.unconfirmed': [
        '已请求删除该凭据引用，但无法确认结果；未视为已登出',
        'The credential reference removal was requested, but the result could not be confirmed; not treated as signed out',
    ],
    // record 臂三分支回收（分支判据与删除执行复用 的归属证明）。
    'logout.record.removed_reclaimed': [
        '已删除该凭据；本工具写入的路由配置与启用记录已一并移除',
        'The credential was deleted; the route profile and enablement marker written by this tool were removed with it',
    ],
    'logout.record.removed_kept': [
        '已删除该凭据；该路由配置在自动启用后被改写过，已保留你的修改，本工具的启用记录已清除',
        'The credential was deleted; the route profile was modified after auto-enable, so your changes were kept and the enablement marker written by this tool was cleared',
    ],
    'logout.record.removed_unowned': [
        '已删除该凭据；该路由的配置不是本工具写入的，保持原样',
        'The credential was deleted; the route profile was not written by this tool and is left untouched',
    ],
    'logout.record.removed_reclaim_uncertain': [
        '已删除该凭据；但路由配置的回收未完全确认：{detail}',
        'The credential was deleted; reclaiming the route profile could not be fully confirmed: {detail}',
    ],
    'logout.record.reclaim_skipped': [
        '已删除该凭据；设置服务不可用，未检查该路由的配置归属',
        'The credential was deleted; the settings service is unavailable so the route profile ownership was not inspected',
    ],
    'logout.record.delete_failed': ['删除该凭据失败：{message}', 'Deleting the credential failed: {message}'],
    'logout.record.still_there': [
        '删除后仍能读到该凭据；未视为已登出，可重试 /logout',
        'The credential is still readable after deletion; not treated as signed out — retry /logout',
    ],
    // （登出修复）：读失败≠没有 / 归属重放 / 事后确认。措辞
    //  纪律同上：只有事后重新解析/读取为空才可称「已登出」；读失败、路由改读
    //  引用、凭据被写回都如实呈现且明确「未删除任何内容/未视为已登出」。
    'logout.record.state_unverifiable': [
        '无法读取路由配置状态，无法确认该路由当前读取哪个凭据；未删除任何内容，请重试 /logout',
        'Could not read the route configuration state, so which credential the route currently uses cannot be confirmed; nothing was deleted — retry /logout',
    ],
    'logout.record.route_changed': [
        '该路由的凭据来源在操作期间已改为引用，不再读取该凭据；已拒绝这次过期删除，未删除任何内容；请重新打开 /logout 刷新列表',
        'The route switched to a reference credential during the operation and no longer reads this credential; the stale deletion was refused and nothing was deleted — reopen /logout to refresh the list',
    ],
    'logout.record.reappeared': [
        '该凭据在登出过程中又被写回（可能来自其它会话或工具）；该路由并未保持登出状态，请重新打开 /logout 核对',
        'The credential was written back during sign-out (possibly by another session or tool); the route is not signed out — reopen /logout to double-check',
    ],
    'logout.record.reclaim_stopped': [
        '已删除该凭据；但本工具的启用记录在操作期间已不在，回收已停止：该路由的配置原样保留',
        'The credential was deleted, but the enablement marker written by this tool was no longer present during the operation, so reclaiming was stopped: the route profile is left untouched',
    ],
    'logout.ref.binding_changed': [
        '已删除该凭据引用（{ref}）；但该路由的引用绑定在操作期间已变化，当前读取其它凭据；未视为已登出，请重新打开 /logout 刷新列表',
        'The credential reference ({ref}) was removed, but the route\'s reference binding changed during the operation and now reads a different credential; not treated as signed out — reopen /logout to refresh the list',
    ],
    // 换绑分支的最终判定按新绑定的现读结果——新绑定为空 → 已登
    // 出成立；旧引用的外部补位只作附加说明，不覆盖结论。
    'logout.ref.rebound_removed': [
        '已删除该凭据引用（{ref}）；该路由的当前引用已无凭据，已登出（注：旧引用仍由其它来源提供：{source}）',
        'The credential reference ({ref}) was removed; the route\'s current reference has no credential — signed out (note: the old reference is still provided by another source: {source})',
    ],
    // 同族（协调者追加）：目标状态读不可确认时列表面的中性降级（不开
    // 空列表——静默空列表等于谎称「当前没有已登录的目标」）。
    'logout.list.unreadable': [
        '无法读取凭据状态，无法确认当前已登录的目标；未做任何更改，请重试 /logout',
        'Could not read the credential state, so the signed-in targets cannot be confirmed; nothing was changed — retry /logout',
    ],
    // 删除已执行之后的刷新读取失败——措辞与首开列表的「未做任
    // 何更改」分流：改动已完成但列表读不到，浮层要关闭并如实交代。
    'logout.list.refresh_unreadable': [
        '登出操作已执行；但登录列表当前无法读取，已关闭列表，请重新打开 /logout 核对结果',
        'The sign-out operation ran, but the list state could not be read afterwards; the list was closed — reopen /logout to double-check the result',
    ],
    // record 臂的回收状态不可确认格（对应 revoke_state_unconfirmed）。
    'logout.record.reclaim_unconfirmed': [
        '已删除该凭据；但该路由配置的状态在回收期间无法读取，本工具未改动它；请重新打开 /logout 核对',
        'The credential was deleted; the route profile state could not be read during reclaiming and was left untouched by this tool — reopen /logout to double-check',
    ],
    // Team/工作区自有错误（按操作/类型分别映射，不解析英文字符串）
    'ws.error.job_unavailable': ['命令已结束或不属于当前会话', 'Job is stale or belongs to another session'],
    'ws.error.job_finished': ['命令已结束', 'Job already finished'],
    'ws.error.member_unavailable': ['成员不可打断或已不在', 'Member is unavailable or cannot be interrupted'],
    'ws.error.interrupt_unavailable': ['当前环境不支持打断成员', 'Member interrupt is unavailable'],
    'ws.error.transcript_unavailable': ['成员记录不可用或成员已不在', 'Member is stale or unknown'],
    'ws.error.transcript_query_unavailable': ['会话记录服务不可用', 'Session query is unavailable'],
    'ws.error.member_not_open': ['请先打开成员会话再发送输入', 'Open the member conversation before sending input'],
    'ws.error.member_not_owned': ['该成员已不属于当前主会话', 'The member is no longer owned by this root'],
    'ws.error.member_active_required': ['成员需处于活跃状态才能改标题', 'The member must be active to change its title'],
    'ws.error.member_input_unavailable': ['当前环境不支持向成员发送输入', 'Member input unavailable'],
    'ws.error.session_mismatch': ['会话记录返回了其他会话', 'Session query returned a different session'],
    // source/purpose labels (TS owns classification wording; Rust renders
    // the hint verbatim and adds no host vocabulary).
    'display.context.system': ['系统指令', 'System instructions'],
    'display.context.developer': ['系统指令 · {kind}', 'System instructions · {kind}'],
    'display.context.instructions': ['工作区规则 · {names}', 'Workspace rules · {names}'],
    'display.context.instructions_plain': ['工作区规则', 'Workspace rules'],
    'display.context.skill_catalog': ['技能目录 · {n} 项', 'Skill catalog · {n} items'],
    'display.context.skill_invocation': ['技能调用 · {name}', 'Skill invocation · {name}'],
    'display.context.runtime': ['运行环境', 'Runtime context'],
    'display.context.time': ['运行环境 · 时间', 'Runtime · time'],
    'display.context.tmux': ['运行环境 · tmux', 'Runtime · tmux'],
    'display.context.working_directory': ['工作目录变更', 'Working directory change'],
    'display.context.form': ['上下文 · {kind}', 'Context · {kind}'],
    'display.context.goal': ['目标续作 · 回合 {round}', 'Goal continuation · round {round}'],
    'display.context.goal_plain': ['目标续作', 'Goal continuation'],
    'display.context.compact_checkpoint': ['压缩检查点 · 摘要', 'Compaction checkpoint · summary'],
    'display.context.plan_mode': ['计划模式 · {summary}', 'Plan mode · {summary}'],
    'display.context.plan_mode_plain': ['计划模式上下文', 'Plan mode context'],
    'display.notice.summary': ['通知 · {summary}', 'Notice · {summary}'],
    'display.notice.plain': ['通知', 'Notice'],
    'display.notice.subagent': ['子代理结束 · {id}', 'Subagent settled · {id}'],
    'display.notice.subagent_summary': ['子代理结束 · {id} · {summary}', 'Subagent settled · {id} · {summary}'],
    'display.notice.approval': ['审批策略变更', 'Approval policy change'],
    'display.notice.question_reply': ['提问回复', 'Question reply'],
    'display.notice.team_message': ['团队消息 · {name}', 'Team message · {name}'],
    'display.notice.team_message_plain': ['团队消息', 'Team message'],
    'display.context.workspace_changes': ['工作区变更 · 回合 {n}', 'Workspace changes · turn {n}'],
    'display.context.workspace_changes_plain': ['工作区变更', 'Workspace changes'],
    'display.route.model_selection': ['模型切换 · {summary}', 'Model switch · {summary}'],
    'display.route.model_selection_plain': ['模型切换', 'Model switch'],
    'display.route.header_change': ['模型/配置变更 · {route}', 'Model/config change · {route}'],
    'display.route.header_change_plain': ['模型/配置变更', 'Model/config change'],
    'display.route.context': ['路由 · {route}', 'Route · {route}'],
    'display.lifecycle.title_request': ['标题生成请求 · {provider}', 'Title request · {provider}'],
    'display.lifecycle.title_request_plain': ['标题生成请求', 'Title request'],
    'display.lifecycle.inbox_splice': [
        '入队 · {target} +{inserted} -{removed}',
        'Queue · {target} +{inserted} -{removed}',
    ],
    'display.lifecycle.command': ['命令 · {name}', 'Command · {name}'],
    'display.lifecycle.approval_policy': ['审批策略', 'Approval policy'],
    'display.lifecycle.permission': ['权限预设', 'Permission preset'],
    'display.lifecycle.sandbox': ['沙箱模式', 'Sandbox mode'],
    'display.lifecycle.tool_jobs': ['后台任务通知', 'Job notice'],
    'display.content.session_reference': ['会话引用 · {n} 条', 'Session reference · {n}'],
    'display.content.agent_message': ['代理消息 · {id}', 'Agent message · {id}'],
    'display.unknown.kind': ['来源未声明 · {kind}', 'Undeclared source · {kind}'],
    'display.unknown.event': ['未知事件 · {kind}', 'Unknown event · {kind}'],
};
/** scope id → 显示名（反馈文案用）。 */
export function scopeLabel(scope) {
    return t('scope.' + scope);
}
/** 查表 + 插值：`t('cmd.timeline.desc')`。缺键回退 zh，再缺回退键名。 */
export function t(key, params, locale = uiLocale()) {
    const entry = STRINGS[key];
    const table = entry === undefined ? key : locale === 'en' ? (entry[1] || entry[0]) : entry[0];
    if (params === undefined || !table.includes('{'))
        return table;
    return table.replace(/\{(\w+)\}/g, (match, name) => {
        const value = params[name];
        return value === undefined ? match : String(value);
    });
}
//# sourceMappingURL=i18n.js.map