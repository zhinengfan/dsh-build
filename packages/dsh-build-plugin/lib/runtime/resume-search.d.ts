/** 远端结果回推载荷里的一行。 */
export type ResumeSearchItem = {
    sessionId: string;
    snippet: string;
};
/** One settled Manual Shell execution derived from the same Session Log. */
export interface ShellSearchFact {
    /** Stable execution identity (dedupe primary key). */
    readonly executionId: string;
    /** Stable official message id (the later delivered user/message shares it). */
    readonly messageId: string;
    /** This carrier's own text only — never joined with another execution. */
    readonly text: string;
}
/** Per-session shell facts captured for one `/resume` open. */
export type ShellSearchFacts = ReadonlyMap<string, readonly ShellSearchFact[]>;
interface ShellLogEvent {
    readonly type?: unknown;
    readonly data?: unknown;
}
/**
 * Derive settled Manual Shell execute facts from one Session Log.
 *
 * Only `agent/inbox/spliced` inserts are read; a later delivered
 * `user/message` is deliberately not a second source, so the same execution
 * cannot be counted twice. Dedupe is by the carrier's stable executionId and
 * message.id. Each fact keeps its own text; callers must match facts
 * individually, never a concatenation (which could invent a phrase spanning
 * two unrelated executions).
 */
export declare function shellSearchFactsOf(events: readonly ShellLogEvent[] | undefined): readonly ShellSearchFact[];
/**
 * The official literal-text filter semantics (session-query
 * `compileSessionTextFilter`), used only for Shell facts the official FTS
 * index cannot see. This is not FTS token matching and makes no claim to be
 * one: trim, split on whitespace, escape regex metacharacters, join with
 * `\s+`, and match case-insensitively.
 */
export declare function compileShellLiteralQuery(query: string): RegExp | null;
/**
 * Merge official hits with Shell-only facts. Official items keep their order
 * and are never replaced; a session already present is not added again (a
 * delivered carrier therefore cannot double-hit). Each candidate session is
 * matched fact by fact, so two executions can never form a phrase together.
 */
export declare function mergeShellSearchHits(officialItems: readonly ResumeSearchItem[], facts: ShellSearchFacts | undefined, query: string): ResumeSearchItem[];
/** 大小写不敏感子串匹配（查询会 trim；空查询恒真）。 */
export declare function matchesResumeQuery(row: {
    sessionId: string;
    title?: string;
    snippet?: string;
}, query: string): boolean;
/** 本地过滤：query 为空返回原数组（顺序不变）。 */
export declare function filterResumeRows<T extends {
    sessionId: string;
    title?: string;
    snippet?: string;
}>(rows: readonly T[], query: string): T[];
/**
 * 把远端命中并入行表：按 id 并集，远端只为**已存在的行**补 `snippet`
 * （未知 id 丢弃 —— 远端索引可能落后于持久化清单，行表不因此膨胀）。
 * 返回新数组与新对象，不改入参。
 */
export declare function mergeResumeHits<T extends {
    sessionId: string;
}>(rows: readonly T[], hits: readonly ResumeSearchItem[]): T[];
/**
 * 该 query 下要展示的行：先并集（补 snippet），再本地过滤（title/id/snippet
 * 任一命中即保留）。query 为空时返回原行表（搜索关闭 = 列表回到全量）。
 */
export declare function visibleResumeRows<T extends {
    sessionId: string;
    title?: string;
    snippet?: string;
}>(rows: readonly T[], query: string, hits?: readonly ResumeSearchItem[]): T[];
/** 搜索结果是否仍属于当前这次查询（query 与 revision 双条件）。 */
export declare function isCurrentResumeSearch(pending: {
    query: string;
    revision: number;
} | null, result: {
    query: string;
    revision: number;
}): boolean;
/** 官方搜索命中 → 呈现行（纯映射；防御畸形条目）。 */
export declare function toResumeSearchItems(hits: readonly unknown[]): ResumeSearchItem[];
export {};
