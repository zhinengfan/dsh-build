import { type EntryAddress, type JsonValue, type PresentationEvent, type RequestBinding, type TuiAction } from '../types.js';
import { type RuntimeState } from './state.js';
/** Check the native callback against the published window, before routing
 * sessionId (which can instead be the target of a picker or member action). */
export declare function acceptsNativeAction(state: RuntimeState, action: TuiAction): boolean;
export declare function bindRequest(owner: EntryAddress, kind: RequestBinding['kind'], callId?: string): RequestBinding;
export declare function requestControl(kind: 'approval_request' | 'approval_decided' | 'question' | 'question_settled' | 'plan_review_settled', { sessionId, instance, requestId, revision, callId }: RequestBinding, fields: Record<string, JsonValue>): PresentationEvent;
/** A response must name the exact owner, nonce and revision of the live
 * callback or authorized record. A display change alone cannot settle it. */
export declare function matchesRequest(request: RequestBinding, action: TuiAction): boolean;
/** 单一 control 推送出口（tuiReady 门控，同 pushCommandResult 语义）。
 *
 * 出口盖章 —— 每条 control 事件离场前盖当前会话呈现地址
 * （幂等：已带址不覆盖）。command_result / status_snapshot / picker /
 * input_lock 等全部 control 出口都经此函数，一处盖章即全覆盖；无绑定会话
 * （boot picker 相、切换 dispose 窗口）不盖章，走两侧缺省语义（按当前
 * 活动会话处理）。 */
export declare function pushControlNew(state: RuntimeState, event: PresentationEvent): void;
/** Monotonic lock request counter (unique per process; ids never reused). */
export declare const inputLockSeq: {
    value: number;
};
