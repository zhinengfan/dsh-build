/**
 * dsh-build — Ask-User-Question bridge (dsh-api-surface).
 *
 * Registers the `user-questions/request` scoped waterfall listener (present
 * since before rc.7; verified still waterfall at 0.1.5-rc.1): an
 * agent-owned request pushes a `question` control event (pending question
 * node in the TUI), the user picks options, and `answer()` resolves the
 * request promise through the waterfall. Legacy requests (no timed wait)
 * settle with an empty answer set on abort/teardown (the tool's own abort
 * path); timed requests (`wait.timed === true`) settle honestly: a signal
 * abort rejects with the original `signal.reason` (the host's
 * `UserQuestionError`, e.g. `ASK_TIMED_OUT`), teardown rejects with the
 * host's `UserQuestionError` code `ASK_ABORTED`, and a timed question is
 * never fabricated as a committed empty answer.
 *
 * Answer surface: option menus (Space toggles the cursor option; Enter/digits
 * select the cursor/numbered option and advance, submitting on the last
 * question) plus a free-text row for an item whose payload carries no options
 * (the host accepts it as `AskUserQuestionAnswerItem.custom`; Enter submits or
 * explicitly skips). The card never invents option labels.
 */
import type { Agent } from '@deepseek-ai/dsh-agent';
import { type AskUserQuestionAnswer, type AskUserQuestionItem } from '@deepseek-ai/dsh-user-questions';
import type { JsonValue, PresentationEvent } from './types.js';
/** JSON-safe question DTO for the Rust pending-question node. */
export declare function questionToDto(item: AskUserQuestionItem): JsonValue;
type PlanDecision = 'approve' | 'continue' | 'close';
/** One bridge per live-session entry；requestId 进程唯一。 */
export declare class QuestionBridge {
    private readonly pushControl;
    private readonly pending;
    constructor(pushControl: (event: PresentationEvent) => void);
    /**
     * Register the answerer on the exact live agent scope; returns a disposer.
     * The official user-question service composes this listener through the
     * `user-questions/request` waterfall and routes agent-owned requests by the
     * request's exact live agent identity.
     */
    install(agent: Pick<Agent, 'ctx'>): () => void;
    /** The user answered: resolve the pending provider promise (if any). */
    answer(requestId: string, answers: AskUserQuestionAnswer['answers']): boolean;
    decidePlan(requestId: string, decision: PlanDecision, feedback?: string, callId?: string): boolean;
    /** Unresolved question request count (resume guard data source). */
    pendingCount(): number;
    /**
     * 未决提问 requestId 全量枚举 —— 「零永久搁置」的可核查面
     * 与按会话待确认表（runtime/state.ts `pendingConfirmationsOf`）的读源。
     * 只读；顺序 = 登记序（Map 插入序），不作合同。 */
    pendingRequestIds(): string[];
    /**
     * （重建契约）：本会话**成为当前窗口**时由 bind 出口
     * （lifecycle.enterChat，重放批之后）调用 —— 把待答表里仍挂起的提问以
     * **同一 requestId 原样重推**（首推事件对象原发），供 Rust 在
     * session_reset 清场后重建提问卡。合同边界：不新建提问、不改 requestId、
     * 不重发模型请求（waterfall promise 原样未动）；已 settle 的表项不在表内
     * 自然不重推。后台桥的 sink 自带窗口门，本方法只在窗口门放行
     * 时真正出屏 —— 由调用时点（bind 完成后本条目即窗口）保证。返回重推数
     * （诊断/测试面）。 */
    repushPending(): number;
    /** Abort every pending question (teardown). */
    clear(): void;
}
export {};
