import { withSessionAddress, type PresentationEvent } from '../types.js';
import { currentSessionIdOf, type RuntimeState } from './state.js';

/** 单一 control 推送出口（tuiReady 门控，同 pushCommandResult 语义）。
 *
 * 出口盖章 —— 每条 control 事件离场前盖当前会话呈现地址
 * （幂等：已带址不覆盖）。command_result / status_snapshot / picker /
 * input_lock 等全部 control 出口都经此函数，一处盖章即全覆盖；无绑定会话
 * （boot picker 相、切换 dispose 窗口）不盖章，走两侧缺省语义（按当前
 * 活动会话处理）。 */

export function pushControlNew(state: RuntimeState, event: PresentationEvent): void {
  if (state.native !== null && state.tuiReady) {
    state.native.pushEvents([withSessionAddress(event, currentSessionIdOf(state))]);
  }
}

/** Monotonic lock request counter (unique per process; ids never reused). */
export const inputLockSeq = { value: 0 };
