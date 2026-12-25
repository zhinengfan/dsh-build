/**
 * dsh-build — `/resume` 全文搜索的纯数据面。
 *
 * 分工：Rust 侧持有行表与本地标题过滤（即时反馈，零往返），宿主负责**内容**
 * 搜索（官方 `ctx.sessionQuery.searchSessions`，FTS 词元语义）并把结果压成
 * `{ sessionId, snippet }` 对回推。本模块只做纯函数：
 *
 * - `filterResumeRows()`：本地过滤（大小写不敏感子串，title 与 id 都算命中）；
 * - `mergeResumeHits()`：把远端命中并入本地行表（**按 id 并集**：远端命中只
 *   给已有的行补 `snippet`，未知 id 丢弃 —— 行表仍是唯一权威，搜索不引入
 *   第二条会话清单）；
 * - `visibleResumeRows()`：两者合一，得到该 query 下应展示的行。
 *
 * 排序不在这里重做：搜索是同一份行表上的**过滤**，顺序仍由
 * `assembleSessionListRows` 的展示序（手动置顶在前、其余按本次打开的冻结兄弟序）
 * 决定 —— 一个列表一个顺序契约，避免「搜索时换一套排序」把置顶/草稿/归档语义
 * 搞乱。
 */
import { shellCarrierIdentity } from '../shell.js';

/** 远端结果回推载荷里的一行。 */
export type ResumeSearchItem = { sessionId: string; snippet: string };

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

/** Text blocks of one message-shaped carrier; other block types contribute nothing. */
function carrierText(message: unknown): string {
  if (message === null || typeof message !== 'object') return '';
  const content = (message as { content?: unknown }).content;
  if (!Array.isArray(content)) return '';
  const parts: string[] = [];
  for (const block of content) {
    if (block === null || typeof block !== 'object') continue;
    if ((block as { type?: unknown }).type !== 'text') continue;
    const text = (block as { text?: unknown }).text;
    if (typeof text === 'string' && text.trim().length > 0) parts.push(text);
  }
  return parts.join('\n').trim();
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
export function shellSearchFactsOf(
  events: readonly ShellLogEvent[] | undefined,
): readonly ShellSearchFact[] {
  if (events === undefined) return [];
  const facts: ShellSearchFact[] = [];
  const seenExecutions = new Set<string>();
  const seenMessages = new Set<string>();
  for (const event of events) {
    if (event?.type !== 'agent/inbox/spliced') continue;
    const data = event.data;
    const inserted = data !== null && typeof data === 'object'
      ? (data as { inserted?: unknown }).inserted
      : undefined;
    if (!Array.isArray(inserted)) continue;
    for (const message of inserted) {
      const identity = shellCarrierIdentity(message);
      if (identity === null) continue;
      if (seenExecutions.has(identity.executionId) || seenMessages.has(identity.messageId)) continue;
      const text = carrierText(message);
      if (text.length === 0) continue;
      seenExecutions.add(identity.executionId);
      seenMessages.add(identity.messageId);
      facts.push({ executionId: identity.executionId, messageId: identity.messageId, text });
    }
  }
  return facts;
}

/**
 * The official literal-text filter semantics (session-query
 * `compileSessionTextFilter`), used only for Shell facts the official FTS
 * index cannot see. This is not FTS token matching and makes no claim to be
 * one: trim, split on whitespace, escape regex metacharacters, join with
 * `\s+`, and match case-insensitively.
 */
export function compileShellLiteralQuery(query: string): RegExp | null {
  const trimmed = query.trim();
  if (trimmed.length === 0) return null;
  const pattern = trimmed
    .split(/\s+/u)
    .map((part) => part.replace(/[.*+?^${}()|[\]\\]/gu, '\\$&'))
    .join('\\s+');
  return new RegExp(pattern, 'iu');
}

/**
 * Merge official hits with Shell-only facts. Official items keep their order
 * and are never replaced; a session already present is not added again (a
 * delivered carrier therefore cannot double-hit). Each candidate session is
 * matched fact by fact, so two executions can never form a phrase together.
 */
export function mergeShellSearchHits(
  officialItems: readonly ResumeSearchItem[],
  facts: ShellSearchFacts | undefined,
  query: string,
): ResumeSearchItem[] {
  const pattern = compileShellLiteralQuery(query);
  if (pattern === null || facts === undefined || facts.size === 0) return [...officialItems];
  const seen = new Set(officialItems.map((item) => item.sessionId));
  const additions: ResumeSearchItem[] = [];
  for (const [sessionId, sessionFacts] of facts) {
    if (seen.has(sessionId)) continue;
    for (const fact of sessionFacts) {
      const match = pattern.exec(fact.text);
      if (match === null) continue;
      const start = Math.max(0, match.index - 60);
      const end = Math.min(fact.text.length, match.index + Math.max(match[0].length, 1) + 180);
      additions.push({ sessionId, snippet: fact.text.slice(start, end) });
      seen.add(sessionId);
      break;
    }
  }
  return [...officialItems, ...additions];
}


/** 大小写不敏感子串匹配（查询会 trim；空查询恒真）。 */
export function matchesResumeQuery(
  row: { sessionId: string; title?: string; snippet?: string },
  query: string,
): boolean {
  const needle = query.trim().toLowerCase();
  if (needle.length === 0) return true;
  const haystacks = [row.title, row.sessionId, row.snippet];
  return haystacks.some(
    (value) => typeof value === 'string' && value.toLowerCase().includes(needle),
  );
}

/** 本地过滤：query 为空返回原数组（顺序不变）。 */
export function filterResumeRows<T extends { sessionId: string; title?: string; snippet?: string }>(
  rows: readonly T[],
  query: string,
): T[] {
  if (query.trim().length === 0) return [...rows];
  return rows.filter((row) => matchesResumeQuery(row, query));
}

/**
 * 把远端命中并入行表：按 id 并集，远端只为**已存在的行**补 `snippet`
 * （未知 id 丢弃 —— 远端索引可能落后于持久化清单，行表不因此膨胀）。
 * 返回新数组与新对象，不改入参。
 */
export function mergeResumeHits<T extends { sessionId: string }>(
  rows: readonly T[],
  hits: readonly ResumeSearchItem[],
): T[] {
  if (hits.length === 0) return [...rows];
  const byId = new Map(hits.map((hit) => [hit.sessionId, hit.snippet]));
  return rows.map((row) => {
    const snippet = byId.get(row.sessionId);
    return snippet === undefined ? row : { ...row, snippet };
  });
}

/**
 * 该 query 下要展示的行：先并集（补 snippet），再本地过滤（title/id/snippet
 * 任一命中即保留）。query 为空时返回原行表（搜索关闭 = 列表回到全量）。
 */
export function visibleResumeRows<T extends { sessionId: string; title?: string; snippet?: string }>(
  rows: readonly T[],
  query: string,
  hits: readonly ResumeSearchItem[] = [],
): T[] {
  return filterResumeRows(mergeResumeHits(rows, hits), query);
}

/** 搜索结果是否仍属于当前这次查询（query 与 revision 双条件）。 */
export function isCurrentResumeSearch(
  pending: { query: string; revision: number } | null,
  result: { query: string; revision: number },
): boolean {
  return pending !== null && pending.query === result.query && pending.revision === result.revision;
}

/** 官方搜索命中 → 呈现行（纯映射；防御畸形条目）。 */
export function toResumeSearchItems(hits: readonly unknown[]): ResumeSearchItem[] {
  const items: ResumeSearchItem[] = [];
  for (const raw of hits) {
    if (raw === null || typeof raw !== 'object') continue;
    const record = raw as { header?: { id?: unknown; origin?: unknown }; bestMatch?: { snippet?: unknown } };
    if (record.header?.origin === 'side') continue;
    const id = record.header?.id;
    if (typeof id !== 'string' || id.length === 0) continue;
    const snippet = record.bestMatch?.snippet;
    items.push({ sessionId: id, snippet: typeof snippet === 'string' ? snippet : '' });
  }
  return items;
}
