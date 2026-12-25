/** A branch includes the selected turn/end event, regardless of its reason. */
import type { JsonValue } from './types.js';
/** 已结束回合的展示行（payload `turns` 元素）。 */
export interface ForkTurnPayload {
    /** DSH turn 序号（turn/start 与 turn/end 的 `data.turn`）。 */
    turn: number;
    /** inclusive 源 seq = 该 turn `turn/end` 事件的 seq（fork 切到此处）。 */
    boundary: number;
    /** 该 turn 的用户消息摘要（单行、截断；无用户消息时回退 turn 序号）。 */
    label: string;
}
/** `rewind_picker` 控制事件 payload（与原 fork_picker 同形）。 */
export interface ForkPickerPayload {
    sourceSessionId: string;
    /** Highest durable Session Log sequence represented by this fold. */
    projectionRevision: number;
    turns: ForkTurnPayload[];
}
/** Session Log 事件的最小读面（header.id / seq / snapshotEvents() 只读折算）。
 * `Session.events` 自 0.1.2-alpha.4 起移除（0.1.2-rc.1 已不在类声明上）；
 * 唯一公开只读面是 `snapshotEvents()`。 */
export interface ForkSourceSessionLike {
    header: {
        id: string;
    };
    seq: number;
    snapshotEvents(): ReadonlyArray<{
        seq: number;
        type: string;
        data: JsonValue;
    }>;
}
/**
 * 从权威 Session Log 折出 fork 起点行（只读，不改日志）：
 * - 每个**已结束** turn（存在 `turn/end` 且 `data.turn` 为数字）一行，
 *   `boundary` = 该 `turn/end` 的 seq —— 切片恰好止于 turn 边界事件，结构上
 *   不可能触发 OPEN_TURN（进行中的 turn 不参与 fork）；
 * - label 取该 turn 内最近一条 `user/message` 的文本摘要（content 为字符串
 *   或 `{type:'text',text}` 块数组；换行折叠为空格、截断到 32 字符）——
 *   turn/end 之后重置，标签只描述该 turn 自己的输入，无输入回退 turn 序号；
 * - 同一 turn 多条 `turn/end`（理论上不存在）按日志序去重、后者覆盖。
 */
export declare function buildForkPickerPayload(session: ForkSourceSessionLike | null): ForkPickerPayload;
