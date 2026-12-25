/** turn 行标签的截断上限（字符；浮层单行展示）。 */
const LABEL_MAX_CHARS = 32;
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
export function buildForkPickerPayload(session) {
    const turns = new Map();
    let lastUserText;
    let projectionRevision = 0;
    if (session !== null) {
        for (const event of session.snapshotEvents()) {
            // The Session Log is the only message authority.  The last durable
            // sequence, rather than a second mutable projection counter, is the
            // branch picker's as-of revision.  Generation still distinguishes a
            // child session whose sequence starts over.
            projectionRevision = Math.max(projectionRevision, event.seq);
            if (event.type === 'user/message') {
                const text = userMessageText(event.data);
                if (text !== undefined)
                    lastUserText = text;
            }
            else if (event.type === 'turn/end') {
                const turn = readTurnNumber(event.data);
                if (turn === undefined)
                    continue;
                turns.set(turn, {
                    turn,
                    boundary: event.seq,
                    label: summarizeLabel(lastUserText, turn),
                });
                // turn 边界重置：标签只描述该 turn 自己的用户输入。
                lastUserText = undefined;
            }
        }
    }
    return {
        sourceSessionId: session?.header.id ?? '',
        projectionRevision,
        turns: [...turns.values()],
    };
}
/** user/message 数据里的文本摘要（字符串 content 或 text 块数组）。 */
function userMessageText(data) {
    if (data === null || typeof data !== 'object' || Array.isArray(data)) {
        return undefined;
    }
    const { content, source } = data;
    if (source !== undefined && (source === null || typeof source !== 'object'
        || Array.isArray(source) || source.kind !== 'user'))
        return undefined;
    if (typeof content === 'string')
        return content;
    if (Array.isArray(content)) {
        const parts = [];
        let hasAttachment = false;
        for (const block of content) {
            if (block === null || typeof block !== 'object' || Array.isArray(block))
                continue;
            if (block.type === 'text' && typeof block.text === 'string' && block.text.trim() !== '')
                parts.push(block.text);
            if (block.type === 'file' || block.type === 'image')
                hasAttachment = true;
        }
        return parts.length > 0 ? parts.join(' ') : hasAttachment ? '[附件]' : undefined;
    }
    return undefined;
}
/** turn/end 数据里的 turn 序号（缺数字 = 无法映射，跳过该事件）。 */
function readTurnNumber(data) {
    if (data === null || typeof data !== 'object' || Array.isArray(data)) {
        return undefined;
    }
    const turn = data.turn;
    return typeof turn === 'number' && Number.isFinite(turn) ? turn : undefined;
}
/** 单行截断标签；无用户文本回退 turn 序号本身。 */
function summarizeLabel(text, turn) {
    const base = text ?? `Turn ${turn}`;
    const singleLine = base.replace(/\s+/gu, ' ').trim();
    if (singleLine.length === 0)
        return `Turn ${turn}`;
    return singleLine.length > LABEL_MAX_CHARS
        ? `${singleLine.slice(0, LABEL_MAX_CHARS)}…`
        : singleLine;
}
//# sourceMappingURL=fork.js.map