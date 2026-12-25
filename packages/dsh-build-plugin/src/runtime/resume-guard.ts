/**
 * dsh-build — `/resume` guard (behavior contract
 * guard set; the执行 path moved to the in-process resume-existing
 * switch in; the busy arms retired in).
 *
 * dsh is a single-active-observation process（单活动_观察_，
 * 多活动_句柄_）: a switch only changes WHAT is projected, it does not stop
 * the source session. Per busy-session-switch-supersede §3, the four busy
 * arms are retired（回合在跑 / durable 回合边界 / 后台 job / 待审批 / 待提问
 * —— 切走不再取消或搁置它们：保活切换 + 按会话寻址 + 按会话待确认表保证
 * 工作跨切换存续）。The refusal arms that remain:
 *
 *   transition in flight: an fork/rewind/switch transition is mid-flight
 *     (single-active-agent reentry — the rollback semantics' gatekeeper);
 *   - queue non-empty: no local staging lane item and no authoritative DSH
 *     Inbox followup (queue items belong to the current session — switching
 *     would strand them; 命令/队列按会话隔离落地前保留).
 *
 * Retired arms' input fields STAY on `ResumeGuardInput`: other read faces
 * (transition re-checks, queue actions, pickers) still consume the pure
 * helpers, and the fields keep the guard's input description complete. The
 * guard simply no longer refuses on them.
 *
 * The draft arm is NO LONGER a blocker: the Rust side auto-stashes
 * the composer draft per session at resume-apply and restores it on
 * switch-back, so a non-empty draft no longer prevents switching.
 *
 * Violations return a NEUTRAL required-action hint (no error wording): the
 * Rust side owns the hint-line prefix rendering (semantics); TS only ever
 * sends `command_result` + text.
 */

/** Everything the guard consults, as plain data (unit-testable seam). */
import { t } from '../i18n.js';

export interface ResumeGuardInput {
  /** The live agent has an active turn (`agent.status === 'running'`).
   * 忙态臂退役 —— 字段保留（接口完整 + 其它读面复用），守卫不再
   * 据此拒绝（切换只换观察目标，不取消源回合）。 */
  agentRunning: boolean;
  /**
   * durable 回合边界仍开放 —— Session Log 里最后一条
   * turn 边界事件是 `turn/start` 且尚无配平的 `turn/end`。`agent.status` 在
   * 「最后一步已 `step/end`、回合关闭尚未落盘」的窗口里可观测为 `idle`
   * （V- → switch g2：assistant/message + step/end 已在盘、turn/end
   * 缺席时 `/new` 通过守卫切走，运行中回合被 quiesce 的 cancel 静默丢弃）。
   * 红线：Session Log 是唯一事实源，守卫据它补上第二只眼。
   * 该臂退役 —— 当初的丢工作根因（切换 quiesce cancel 源回合）
   * 已被 保活切换拆除（切走零 cancel）；`durableTurnBlocksSwitch`
   * 纯函数仍被切换/队列读面消费，字段保留，守卫不再据此拒绝。
   */
  durableTurnOpen: boolean;
  /** Non-terminal background jobs (`ctx.jobs.list()` running/stopping count). */
  runningBackgroundJobs: number;
  /** Staging lane + DSH Inbox merged queue size (projection snapshot). */
  queueSize: number;
  /** Unresolved approval requests (ApprovalAnswerer waterfall). */
  pendingApprovals: number;
  /** Unresolved Ask-User-Question requests (QuestionBridge waterfall). */
  pendingQuestions: number;
  /** An fork/rewind transition is mid-flight (single-active-agent). */
  transitionInProgress: boolean;
}

/**
 * Fold the durable turn-boundary state of a Session Log: `true` = the LAST
 * boundary event is an unmatched `turn/start` (a turn is open), `false` = the
 * log is balanced (or has no boundary at all). Reverse scan — the latest
 * boundary wins. Cancelled turns are balanced: dsh-agent writes `turn/end`
 * for a claimed-then-stopped turn (consumed-work contract), so an Esc cancel
 * does NOT latch this signal; only a turn whose close never landed does.
 */
export function hasOpenDurableTurn(events: ArrayLike<{ type?: unknown; seq?: unknown }>): boolean {
  return openDurableTurnStartSeq(events) !== null;
}

/**
 * 冷恢复（外部）：开放 tail `turn/start` 的 seq，日志
 * 配平（或无边界）时 `null`。与 `hasOpenDurableTurn` 同一条反向扫描 —— 最后
 * 一条边界事件裁决；seq 不可读时返回 `Infinity`（fail-closed：无法证明是
 * 冷痕迹就不豁免）。
 */
export function openDurableTurnStartSeq(
  events: ArrayLike<{ type?: unknown; seq?: unknown }>,
): number | null {
  for (let i = events.length - 1; i >= 0; i -= 1) {
    const event = events[i] as { type?: unknown; seq?: unknown } | undefined;
    const type = event?.type;
    if (type === 'turn/end') return null;
    if (type === 'turn/start') {
      const seq = event?.seq;
      return typeof seq === 'number' && Number.isFinite(seq) ? seq : Number.POSITIVE_INFINITY;
    }
  }
  return null;
}

/**
 * 冷恢复闭合规则：守卫的 `durableTurnOpen` 臂是否应拒绝切换。
 *
 * 宿主合同（0.1.7-rc.2 复验）：agent-loop `resumeWith` 在加载持久日志时调
 * `interruptedTurnClosers`（dsh-session repair；agent-loop/src/index.ts:855）
 * 并 **append** 合成的 `tool/result` + `step/end` +
 * `turn/end{kind:'interrupted'}` —— 冷崩溃留下的未配平 `turn/start` 在
 * resume/claim 加载时由宿主补写关账，本插件的
 * `state.session.snapshotEvents()` 因此看到的是配平日志。session-query 的
 * cold read 同样追加 closers（cold-read.ts:55），且该行为并非 0.1.7-rc.2
 * 新增 —— 0.1.5-rc.2 就已如此（cold-read.ts 在两 tag 间逐字节相同）。
 * 该场景下守卫无需（也不应）永久锁死 /new 与 /resume。
 *
 * 兜底闭合规则（宿主修复缺位/契约漂移时仍不永久锁死，且不破坏 fail-closed）：
 * 开放 `turn/start` 的 seq **低于本进程加载水位**（`durableTurnLoadWatermark`
 * = 加载时 `session.seq`）= 该回合不可能由本进程开启 —— 它是冷崩溃痕迹，
 * 视为宿主已关账（或将在下次 resume 时被宿主修复），不阻塞切换；切换路径
 * 本身 quiesce（idle cancel 是 no-op）+ flush，不改写日志，源会话的开放
 * tail 保持诚实留盘。seq ≥ 水位 = 本进程开启的回合 —— 含 V- 的
 * 「step/end 已落、turn/end 未落」live 关闭窗口 —— 照旧按 busy 拒绝。
 */
export function durableTurnBlocksSwitch(
  events: ArrayLike<{ type?: unknown; seq?: unknown }>,
  loadWatermark: number,
): boolean {
  const openSeq = openDurableTurnStartSeq(events);
  if (openSeq === null) return false;
  // 水位缺失/非法按 0 处理（fail-closed：无法证明豁免就不豁免；seq 不可读
  // 的开放 tail 已折为 Infinity，任何水位下都阻塞）。
  const watermark = Number.isFinite(loadWatermark) ? loadWatermark : 0;
  return openSeq >= watermark;
}

/**
 * Evaluate the guard. Returns `null` when /resume may proceed, otherwise the
 * required-action hint for the FIRST unmet arm (stable priority:
 * transition > queue).：回合运行中（live 或
 * durable 边界）/ 后台 job / 待审批 / 待提问四类忙态臂已退役 —— 置位一律
 * 放行（null）；输入字段保留仅供接口完整与其它读面复用（见文件头）。
 */
export function evaluateResumeGuard(input: ResumeGuardInput): string | null {
  if (input.transitionInProgress) return t('resume.guard.transition');
  if (input.queueSize > 0) {
    return t(input.queueSize === 1 ? 'resume.guard.queue_one' : 'resume.guard.queue', { n: input.queueSize });
  }
  return null;
}
