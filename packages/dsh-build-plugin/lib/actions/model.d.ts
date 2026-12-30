import type { Context, Logger } from '@deepseek-ai/cordis';
import type { ModelPickerScope, TuiAction } from '../types.js';
import type { ModelSwitchOutcome, ThinkingCommandOutcome } from '../commands.js';
import { type RuntimeState } from '../runtime/state.js';
type PickerApply = Extract<TuiAction, {
    type: 'model-apply';
}>;
/** Admission and selection share a lane. Re-read the exact advertised route after any wait in that lane. */
export declare function applyModelSelection(ctx: Context, state: RuntimeState, logger: Logger, provider: string, model: string, reasoningEffort: string | undefined, revision: number, scope?: ModelPickerScope, picker?: PickerApply): void;
export declare function runModelDirectSwitch(ctx: Context, state: RuntimeState, logger: Logger, name: string, effort: string | undefined): Promise<ModelSwitchOutcome>;
export declare function runEffortCommand(ctx: Context, state: RuntimeState, logger: Logger, arg: string | undefined): Promise<ModelSwitchOutcome>;
/**
 * `/thinking [on|off]` 的 TS 侧实现。
 *
 * Thinking 是**用户级**设置，唯一写入/提交状态归 `ThinkingSetting`（进程级
 * 协调器）：它持有单次写入令牌、最后一次已提交值和 revision，并在写前/写后
 * 读取 user 层确认。`recomputeSettings` 仍是唯一投影入口，pending 期间只把
 * Thinking 字段保持在已提交值，language/display/status 等照常投影，并发通知
 * 不丢；旧写入的迟到回调因 token 不匹配不会触碰新写入或新会话。
 *
 * 命令层只把协调器的结构化结果翻译成本地化提示；不自己读/写 settings，
 * 也不启动定时重试或跨会话清理。
 */
export declare function runThinkingCommand(state: RuntimeState, logger: Logger, mode: 'on' | 'off' | undefined): Promise<ThinkingCommandOutcome>;
export declare function handleModelPickerAction(ctx: Context, state: RuntimeState, logger: Logger, action: TuiAction): boolean;
export {};
