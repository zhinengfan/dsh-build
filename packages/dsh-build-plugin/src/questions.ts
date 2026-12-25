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
import {
  UserQuestionError,
  type AskUserQuestionAnswer,
  type AskUserQuestionItem,
  type AskUserQuestionRequest,
} from '@deepseek-ai/dsh-user-questions';
import type { JsonValue, PresentationEvent } from './types.js';

interface PendingQuestion {
  answer: (answers: AskUserQuestionAnswer['answers']) => void;
  review?: {
    id: string;
    approve: string;
    decline?: string;
    callId?: string;
    close: () => void;
  };
  dispose: () => void;
  /**
   * （重建契约）：首推的 `question` 控制事件原样留存 —— 重推出口
   * （{@link QuestionBridge.repushPending}）据此以**同一 requestId、同形状
   * 载荷**重发（`question` 是非 durable 控制事件，重放卷里没有它；Rust 在
   * session_reset 清场后只能靠重推重建提问卡）。settle 时随表项一并丢弃。
   */
  event: PresentationEvent;
}

/**
 * requestId **进程级**共享
 * 序号器 —— 每个活会话条目各有一个 QuestionBridge 实例（结构），
 * 实例内计数跨会话撞号；requestId 进程唯一后，「待答归属键 =
 * (sessionId, requestId)」由每条目独立桥 + 按会话枚举面（runtime/state.ts
 * `pendingConfirmationsOf`）结构表达，异会话 answer 天然打空（fail-closed
 * 双保险）。合同只钉「同 requestId 重推 + 应答走原 resolver」。
 */
let processQuestionSeq = 0;

/** JSON-safe question DTO for the Rust pending-question node. */
export function questionToDto(item: AskUserQuestionItem): JsonValue {
  const dto: JsonValue = { id: item.id, question: item.question };
  if (item.detail !== undefined) dto.detail = item.detail;
  if (item.header !== undefined) dto.header = item.header;
  if (item.multiSelect === true) dto.multiSelect = true;
  if (item.intent?.kind === 'plan-review') {
    const { kind, approve, callId } = item.intent;
    dto.intent = { kind, approve, ...(callId === undefined ? {} : { callId }) };
  }
  if (Array.isArray(item.options) && item.options.length > 0) {
    dto.options = item.options.map((option) => {
      const o: JsonValue = { label: option.label };
      if (option.description !== undefined) o.description = option.description;
      return o;
    });
  }
  return dto;
}

function planReviewOf(items: readonly AskUserQuestionItem[]) {
  const [item] = items;
  if (items.length !== 1 || item?.intent?.kind !== 'plan-review'
      || item.detail === undefined || item.multiSelect === true) return undefined;
  const options = item.options ?? [];
  const approve = item.intent.approve;
  if (options.length > 2 || !options.some(option => option.label === approve)) return undefined;
  return { id: item.id, approve, decline: options.find(option => option.label !== approve)?.label, callId: item.intent.callId };
}

type PlanDecision = 'approve' | 'continue' | 'close';

/** One bridge per live-session entry；requestId 进程唯一。 */
export class QuestionBridge {
  private readonly pending = new Map<string, PendingQuestion>();

  constructor(private readonly pushControl: (event: PresentationEvent) => void) {}

  /**
   * Register the answerer on the exact live agent scope; returns a disposer.
   * The official user-question service composes this listener through the
   * `user-questions/request` waterfall and routes agent-owned requests by the
   * request's exact live agent identity.
   */
  install(agent: Pick<Agent, 'ctx'>): () => void {
    const disposeListener = agent.ctx.on(
      'user-questions/request',
      (request: AskUserQuestionRequest, _next) =>
        new Promise<AskUserQuestionAnswer>((resolve, reject) => {
          const requestId = `q-${++processQuestionSeq}`;
          const timed = request.wait?.timed === true;
          const questions = request.questions ?? [];
          const review = planReviewOf(questions);
          let settled = false;
          const settle = (commit: () => void) => {
            if (settled) return;
            settled = true;
            this.pending.delete(requestId);
            request.signal?.removeEventListener('abort', onAbort);
            commit();
            if (review !== undefined) {
              this.pushControl({
                seq: 0xffffffff, kind: 'plan_review_settled', payload: { requestId }, control: true,
              });
            }
          };
          const onAbort = () => {
            if (timed || review !== undefined) {
              settle(() =>
                reject(
                  request.signal?.reason ??
                    new UserQuestionError('user question request aborted', 'ASK_ABORTED'),
                ),
              );
            } else {
              settle(() => resolve({ answers: [] }));
            }
          };
          const pending: PendingQuestion = {
            answer: (answers) => settle(() => resolve({ answers })),
            review: review === undefined ? undefined : {
              ...review,
              close: () => settle(() => reject(
                new UserQuestionError('the user cancelled ask_user_question', 'ASK_CANCELLED'),
              )),
            },
            dispose: () =>
              timed || review !== undefined
                ? settle(() =>
                    reject(
                      new UserQuestionError(
                        'question bridge disposed with a question pending',
                        'ASK_ABORTED',
                      ),
                    ),
                  )
                : settle(() => resolve({ answers: [] })),
            // 首推事件原样留存（重推出口的唯一事实源；载荷
            // 同形状由「存的就是首推对象」结构保证，不二次折算）。
            event: {
              seq: 0xffffffff,
              kind: 'question',
              payload: {
                requestId,
                questions: questions.map(questionToDto),
              },
              control: true,
            },
          };
          this.pending.set(requestId, pending);
          if (request.signal?.aborted === true) {
            onAbort();
            return;
          }
          request.signal?.addEventListener('abort', onAbort, { once: true });
          this.pushControl(pending.event);
        }),
    );
    return () => {
      disposeListener();
      this.clear();
    };
  }

  /** The user answered: resolve the pending provider promise (if any). */
  answer(requestId: string, answers: AskUserQuestionAnswer['answers']): boolean {
    const pending = this.pending.get(requestId);
    if (pending === undefined || pending.review !== undefined) return false;
    pending.answer(answers);
    return true;
  }

  decidePlan(requestId: string, decision: PlanDecision, feedback?: string, callId?: string): boolean {
    const pending = this.pending.get(requestId);
    const review = pending?.review;
    if (pending === undefined || review === undefined || review.callId !== callId) return false;
    switch (decision) {
      case 'approve':
        pending.answer([{ id: review.id, selected: [review.approve] }]);
        return true;
      case 'continue': {
        if (review.decline === undefined) return false;
        const custom = feedback?.trim() ? feedback : undefined;
        pending.answer([{
          id: review.id,
          selected: [review.decline],
          ...(custom === undefined ? {} : { custom }),
        }]);
        return true;
      }
      case 'close':
        review.close();
        return true;
      default:
        return false;
    }
  }

  /** Unresolved question request count (resume guard data source). */
  pendingCount(): number {
    return this.pending.size;
  }

  /**
   * 未决提问 requestId 全量枚举 —— 「零永久搁置」的可核查面
   * 与按会话待确认表（runtime/state.ts `pendingConfirmationsOf`）的读源。
   * 只读；顺序 = 登记序（Map 插入序），不作合同。 */
  pendingRequestIds(): string[] {
    return [...this.pending.keys()];
  }

  /**
   * （重建契约）：本会话**成为当前窗口**时由 bind 出口
   * （lifecycle.enterChat，重放批之后）调用 —— 把待答表里仍挂起的提问以
   * **同一 requestId 原样重推**（首推事件对象原发），供 Rust 在
   * session_reset 清场后重建提问卡。合同边界：不新建提问、不改 requestId、
   * 不重发模型请求（waterfall promise 原样未动）；已 settle 的表项不在表内
   * 自然不重推。后台桥的 sink 自带窗口门，本方法只在窗口门放行
   * 时真正出屏 —— 由调用时点（bind 完成后本条目即窗口）保证。返回重推数
   * （诊断/测试面）。 */
  repushPending(): number {
    let count = 0;
    for (const pending of this.pending.values()) {
      this.pushControl(pending.event);
      count += 1;
    }
    return count;
  }

  /** Abort every pending question (teardown). */
  clear(): void {
    for (const { dispose } of this.pending.values()) dispose();
    this.pending.clear();
  }
}
