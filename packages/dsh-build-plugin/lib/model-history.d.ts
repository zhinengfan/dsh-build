import type { ToolResultLike } from './tools.js';
import type { JsonValue } from './types.js';
export declare const MODEL_HISTORY_TOOLS: readonly ["session_search", "session_event_search", "session_trace", "session_event_trace", "session_event_read"];
type HistoryTool = typeof MODEL_HISTORY_TOOLS[number];
export declare function isModelHistoryTool(name: unknown): name is HistoryTool;
type HistoryAdmission = {
    kind: 'ordinary' | 'success';
} | {
    kind: 'failure';
    view: JsonValue;
};
export declare function historyAdmission(name: string | undefined, result: ToolResultLike, historyProgram?: boolean): HistoryAdmission;
export declare function historyResultView(name: HistoryTool, result: ToolResultLike, callerId?: string): JsonValue | undefined;
export {};
