import type { ThemeSetting } from "./theme.js";
/**
 * dsh-build — DSH 0.1.7-rc.2 settings seam adapter.
 *
 * The old seam (`ctx.settings.register(ns, schema, { base })` → `SettingsScope`
 * with `get`/`update`/`watch`) is GONE at 0.1.7-rc.2. The host replacement:
 * the plugin's exported `Config` schema IS its settings declaration, the user
 * layer lives in the active profile's patch for the plugin's entry, and
 * `ctx.settings` (`SettingsForms`) projects the schema into forms and edits
 * the patch. Fields declared `.volatile()` resolve to stable `Volatile<T>`
 * references inside the plugin's own `config` object; a volatile-only patch
 * write hot-commits into those references without remounting the plugin
 * (`cordis-plugin-loader._commitVolatile` re-resolves the full config through
 * the schema first, so an invalid value is logged and the references stay
 * unchanged).
 *
 * This module adapts that seam to the shapes the rest of the plugin already
 * consumes:
 * - `liveSettingsOf(config)` reads the volatile references into the whole
 *   namespace-shaped object `normalizeSettingsScope` expects (the resolved
 *   defaults + composition base + user layer — one merged value now);
 * - `UserSettingsLayer` implements the `UserSettingsScopeLike` face of
 *   `ConfigStore` (`get()` / `update(patch)`), writing through the sanctioned
 *   `ctx.settings.update` form seam;
 * - `watchUserSettings` replaces the old scope watch with the host's
 *   `settings/document-updated` event, filtered to our own entry.
 */
import type { Context } from '@deepseek-ai/cordis';
// The `ctx.settings` / `settings/document-updated` augmentations of the Cordis
// Context live in the dsh-settings types; importing them here applies them.
import type {} from '@deepseek-ai/dsh-settings';
import type { SettingsPathOp } from '@deepseek-ai/dsh-settings';
import type { Logger, Volatile } from '@deepseek-ai/cordis';
import type { PluginConfig, DisplaySectionValue, StatusSectionValue } from '../types.js';
import type { LanguageSetting } from './language.js';
import type {
  JobOutputThrottleSetting,
  SessionStartupSetting,
  StartupModeSetting,
} from './schema.js';
import type { DisplayPresetId, DisplayItemId } from './display-catalog.js';
import type { StatusItemId } from './status-catalog.js';

/**
 * The plugin's own profile entry id (= the settings namespace key). It is the
 * `id` of the dsh-build row in the bundle patch (`cordis.patch.yml`), which is
 * the same string the old `settings.register('dsh-build', …)` namespace used.
 * `ctx.settings.update/describe` address entries by this id.
 */
export const SETTINGS_NS = 'dsh-build';

/** User preferences only; pin state remains owned by workspaceRegistry. */
export interface SessionListEntry {
  lastOpenedAt?: number;
  /** -1 is the empty-log baseline; durable activity sequence numbers start at 0. */
  lastSeenSeq?: number;
  /** Direct source of a fork persisted by dsh-build. Used by /resume only. */
  forkSourceId?: string;
  /**
   * Reserved precise "first absent" anchor. The F- cleanup is
   * the approximate timestamp rule, so nothing writes this field;
   * the planner reads it when present only to delay a delete.
   */
  missingSince?: number;
}

export type SessionListState = Record<string, SessionListEntry>;

export interface SessionForkSource {
  childId: string;
  sourceId: string;
}

type SessionListWrite =
  | { field: 'lastOpenedAt' | 'lastSeenSeq'; value: number }
  | { field: 'forkSourceId'; value: string };

function validSessionListNumber(
  value: unknown,
  field: 'lastOpenedAt' | 'lastSeenSeq' | 'missingSince',
): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) &&
    value >= (field === 'lastSeenSeq' ? -1 : 0);
}

function validForkSource(value: unknown, childId: string): value is string {
  return typeof value === 'string' && value.length > 0 && value.trim() === value && value !== childId;
}

/**
 * 会话列表元数据的近似清理（裁「时间戳近似」）。
 *
 * 合同（session-list-lineage-nesting §5 / 待定子项一现行裁决）：
 * - 清理**只在一次成功的完整列表同步之后**执行；部分失败或读取失败时**不删**。
 * - 删除「连续缺席 ≥30 天（未置顶）/ ≥90 天（置顶）」的条目；置顶判定读宿主
 *   pin 集，归档条目不参与。
 * - 只删本插件自己的偏好/游标条目，**不删 Session Log**。
 *
 * 近似口径：条目上没有任何「该会话还活着」的时间证据时才可能删除，且删除
 * 判据是**最新一条时间戳证据 ≥ 窗口之前**——即 `max(lastOpenedAt,
 * missingSince)` 早于 `now - window`。这不是「精确连续缺席」保证：
 * - 条目在一次完整同步里仍出现 → 无论多旧都不删（会话还存在；清理只删本插件
 *   元数据，绝不删 Session Log）；
 * - 只有 `lastSeenSeq` 的「从未打开」条目没有时间证据，**永不删除**（近似
 *   口径无法证明其缺席时长；精确计算需使用 `missingSince` 精确方案）；
 * - 归档会话仍在持久化列表里，另外归档集命中时也一律不删。
 */
const DAY_MS = 24 * 60 * 60 * 1000;

/** 未置顶条目的保留窗口（连续缺席 ≥30 天）。 */
export const SESSION_LIST_UNPINNED_RETENTION_MS = 30 * DAY_MS;

/** 置顶条目的保留窗口（连续缺席 ≥90 天）。 */
export const SESSION_LIST_PINNED_RETENTION_MS = 90 * DAY_MS;

/** The facts one complete sync supplies to the cleanup planner. */
export interface SessionListPruneOptions {
  /**
   * Every session id the complete sync reported (one-shot subagents included):
   * an id in here still exists, so its metadata is never touched.
   */
  presentSessionIds: ReadonlySet<string>;
  /**
   * The host registry-global pin set. The caller must only prune when this
   * surface resolved: without it the 90-day window cannot be chosen, and a
   * 30-day delete of a pinned entry would break the contract.
   */
  pinnedSessionIds: ReadonlySet<string>;
  /**
   * The host archive set, when the surface resolved. Archived rows are in the
   * persistence list too, but an archived id is never pruned: archive does not
   * participate in cleanup. The frame caller additionally refuses to prune at
   * all while this surface is unavailable (it cannot verify "absent but
   * archived", and a delete is irreversible); keeping the field optional lets
   * the pure planner express that absence.
   */
  archivedSessionIds?: ReadonlySet<string>;
  /** Clock override (epoch ms); defaults to `Date.now()` at the call site. */
  now?: number;
}

/**
 * The newest timestamp evidence an entry carries. `lastSeenSeq` is a cursor,
 * not a time, so it cannot prove anything about absence duration; `missingSince`
 * is read when present (reserved field, no writer in the approximate design)
 * and can only delay pruning relative to `lastOpenedAt` alone.
 *
 * If a writer ever lands for `missingSince`, it MUST clear the anchor when the
 * session reappears: a stale anchor would otherwise let a later disappearance
 * be pruned early. (Zero writers today, so no live entry is affected.)
 */
function newestEvidenceAt(entry: SessionListEntry): number | undefined {
  let newest: number | undefined;
  for (const value of [entry.lastOpenedAt, entry.missingSince]) {
    if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0) continue;
    if (newest === undefined || value > newest) newest = value;
  }
  return newest;
}

/**
 * Pure cleanup decision: the session ids whose `sessionList` entries may be
 * unset. The caller performs the write; nothing here mutates its input.
 *
 * `entries` must be one live snapshot of the user layer, and
 * `presentSessionIds` one COMPLETE sync: a partial sync only produces fewer
 * present ids, so the "complete" gate belongs to the caller (see
 * `gatherPickerSnapshot().complete`).
 */
export function planSessionListPrune(
  entries: SessionListState,
  options: SessionListPruneOptions & { now: number },
): string[] {
  const { presentSessionIds, pinnedSessionIds, archivedSessionIds, now } = options;
  if (!Number.isFinite(now) || now < 0) return [];
  const remove: string[] = [];
  for (const [sessionId, entry] of Object.entries(entries)) {
    if (sessionId.length === 0) continue;
    if (presentSessionIds.has(sessionId)) continue;
    if (archivedSessionIds?.has(sessionId) === true) continue;
    const newest = newestEvidenceAt(entry);
    // No time evidence = "never opened" (cursor-only entry): the approximate
    // policy cannot prove it has been absent long enough, so it is kept.
    if (newest === undefined) continue;
    const retention = pinnedSessionIds.has(sessionId)
      ? SESSION_LIST_PINNED_RETENTION_MS
      : SESSION_LIST_UNPINNED_RETENTION_MS;
    if (now - newest >= retention) remove.push(sessionId);
  }
  return remove;
}

/** The resolved live values of every volatile settings field (a fresh plain object per call). */
export interface LiveSettings {
  presentEnabled?: boolean;
  showTool?: boolean;
  showThinking?: boolean;
  thinkingCollapsed?: boolean;
  showTurn?: boolean;
  showStep?: boolean;
  /** Fullscreen turn-rail preference (flat visibility chain). */
  showTimeline?: boolean;
  display?: DisplaySectionValue;
  status?: StatusSectionValue;
  language?: LanguageSetting;
  theme?: ThemeSetting;
  startupMode?: StartupModeSetting;
  sessionStartup?: SessionStartupSetting;
  jobOutputThrottle?: JobOutputThrottleSetting;
  // 的 `login` 归属标记段**不进** LiveSettings：其形状被既有测试
  // deepStrictEqual 整体钉死（settings-startup），且标记是机器记账面——本
  // 切片只写不读，活引用没有消费方（登出回收 经 settings.describe
  // 的 user 段读）。需要实时值时用下方 readLoginAttribution 读取辅助。
}

/**
 * `login.autoProfiles.<pi-ai 目录 id> → true`（登录自动启用的归属
 * 标记；键存在即「该 provider 的 llm-pi-ai profile `{}` 是本插件写的」）。
 * 与 `Config` 的 `LoginAttributionSchema`（src/index.ts）同形。
 */
export interface LoginAttributionSection {
  autoProfiles?: Record<string, boolean>;
}

/**
 * 读 `login` 归属标记段的当前生效值。`PluginConfig`（types.ts，
 * 本切片合同冻结、不可改）还没有 `login` 列，而 Loader 按 `Config` schema
 * 已把该 volatile ref 解析到运行时 config 上 —— 经局部读取面取值，不放宽
 * 冻结面。ref 缺席（旧二进制 / 测试假 config）→ undefined。
 */
export function readLoginAttribution(config: PluginConfig): LoginAttributionSection | undefined {
  const ref = (config as { login?: Volatile<LoginAttributionSection | undefined> }).login;
  return ref?.get();
}

/**
 * Read the current resolved settings (schema defaults < composition base <
 * user profile patch) out of the plugin's volatile config references. The
 * references are stable across patch writes — each `.get()` returns a fresh
 * immutable snapshot — so re-reading always observes the live values.
 */
export function liveSettingsOf(config: PluginConfig): LiveSettings {
  return {
    showTool: config.showTool?.get(),
    showThinking: config.showThinking?.get(),
    thinkingCollapsed: config.thinkingCollapsed?.get(),
    showTurn: config.showTurn?.get(),
    showStep: config.showStep?.get(),
    showTimeline: config.showTimeline?.get(),
    display: config.display?.get(),
    status: config.status?.get(),
    language: config.language?.get(),
    ...(config.theme !== undefined && { theme: config.theme.get() }),
    startupMode: config.startupMode?.get(),
    sessionStartup: config.sessionStartup?.get(),
    jobOutputThrottle: config.jobOutputThrottle?.get(),
    ...(config.presentEnabled === undefined ? {} : { presentEnabled: config.presentEnabled.get() }),
  };
}

/**
 * The user settings layer of `ConfigStore`: reads resolve through the live
 * references, writes go through the official `ctx.settings.update` form seam
 * (volatile-path validated, revision-guarded by the host, hot-committed into
 * the running plugin). `update` throws when the `dsh-build` entry is absent
 * from the active profile or a patched path is not volatile — the panel
 * surfaces that error instead of silently dropping the write.
 */
export class UserSettingsLayer {
  private sessionListWriteTail: Promise<unknown> = Promise.resolve();

  constructor(
    private readonly ctx: Context,
    private readonly config: PluginConfig,
    private readonly logger?: Logger,
    private readonly boundSettings?: Context['settings'],
  ) {}

  bindForWrite(): UserSettingsLayer {
    return new UserSettingsLayer(this.ctx, this.config, this.logger, this.ctx.settings);
  }

  private get settings() {
    return this.boundSettings ?? this.ctx.settings;
  }

  /** The whole resolved namespace object (same shape the old scope `get()` answered). */
  get(): LiveSettings {
    return liveSettingsOf(this.config);
  }

  /**
   * The raw user-layer section only (never defaults/composition base). A field's
   * presence here marks a real user override — the distinction `/thinking`
   * needs to keep "no persisted user value" as the product's existing auto
   * behavior instead of treating the schema default as a user choice.
   */
  readUserSection(): Record<string, unknown> | undefined {
    // Deliberately propagate read failures: `undefined` means an existing
    // dsh-build entry with no user section, not "we could not tell". A missing
    // descriptor can mean the schema/fiber is unavailable (the host
    // `describe()` only lists active/configurable entries), so it must throw
    // and let callers keep their last known state instead of treating it as
    // "no user value" (= auto).
    return this.commitSnapshot().section;
  }

  get documentPath(): string {
    const profile = this.ctx.get?.("profileContext") as { patchPath?: string } | undefined;
    return profile?.patchPath ?? "active-profile";
  }

  commitSnapshot(): { revision: number; section?: Record<string, unknown>; base?: Record<string, unknown> } {
    const view = this.settings.describe().find((descriptor) => String(descriptor.ns) === SETTINGS_NS);
    if (view === undefined) throw new Error(`Settings entry "${SETTINGS_NS}" is unavailable`);
    return {
      revision: view.revision,
      section: settingsObject(view.user),
      base: settingsObject(view.base),
    };
  }

  /**
   * Merge a patch into the user layer of the `dsh-build` profile entry.
   *
   * 宿主 `SettingsNamespaceView.revision` 的合同明确邀请
   * 客户端「Send it back as `expectedRevision` on a write」——现在接上：
   * describe 现读本条目 revision 作 expectedRevision 传入，并行修改活跃
   * profile patch 时宿主抛 `SETTINGS_CONFLICT`（actions.ts → 「修订冲突」
   * 措辞 + 面板重推）。该分支由此生产可达（此前不传 expected，守卫从未
   * 激活）。条目缺失时 update 本就会抛（无守卫可言），不传 expected。
   */
  async update(patch: object, revision = this.settingsRevision()): Promise<void> {
    await this.settings.update(SETTINGS_NS, patch, revision);
  }

  /**
   * The revision our entry stands at in the host's current view, or
   * `undefined` while `describe()` does not expose it (the fiber is in a
   * transitional state, or the entry is not configurable). Host
   * `SettingsForms.write` compares `expectedRevision` only when it is a
   * number, so `undefined` silently turns a guarded edit into a blind one.
   */
  private settingsRevision(): number | undefined {
    return this.settings
      .describe()
      .find((descriptor) => String(descriptor.ns) === SETTINGS_NS)
      ?.revision;
  }

  /**
   * Path edits use the same namespace and revision source as update(), but a
   * sessionList edit must NEVER fall back to an unguarded write: without
   * `expectedRevision` the host skips its conflict comparison
   * (`dsh-settings` `lib/index.js:511`) and applies our stale plan to the
   * raw config it has just reconciled from disk — which is exactly how a
   * concurrent window's fresh `lastOpenedAt`/`lastSeenSeq` entry could be
   * overwritten or deleted. A missing revision therefore fails open: a kept
   * stale entry or a dropped preference is recoverable, an unguarded unset is
   * not, and callers already treat a throw as "keep the existing state".
   */
  async mutate(ops: readonly SettingsPathOp[]): Promise<void> {
    const revision = this.settingsRevision();
    if (revision === undefined) {
      throw new Error('dsh-build settings entry is not describable; refusing an unguarded sessionList write');
    }
    await this.settings.mutate(SETTINGS_NS, ops, revision);
  }

  async replaceDisplayPreset(preset: string, revision: number | undefined): Promise<void> {
    if (revision === undefined) throw new Error('User settings revision is unavailable');
    await this.settings.mutate(SETTINGS_NS, [
      { op: 'set', path: ['display', 'preset'], value: preset },
      { op: 'set', path: ['display', 'overrides'], value: {} },
    ], revision);
  }

  /** One live user-layer snapshot, never a project/session overlay or a cached list. */
  readSessionList(): SessionListState | undefined {
    try {
      if (this.config.sessionList === undefined) return undefined;
      const raw: unknown = this.config.sessionList.get();
      if (raw === undefined) return {};
      if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) return undefined;
      const entries: [string, SessionListEntry][] = [];
      for (const [id, value] of Object.entries(raw)) {
        if (!id || typeof value !== 'object' || value === null || Array.isArray(value)) continue;
        const entry: SessionListEntry = {};
        for (const field of ['lastOpenedAt', 'lastSeenSeq', 'missingSince'] as const) {
          const number = (value as SessionListEntry)[field];
          if (validSessionListNumber(number, field)) entry[field] = number;
        }
        if ('forkSourceId' in value && validForkSource(value.forkSourceId, id)) {
          entry.forkSourceId = value.forkSourceId;
        }
        entries.push([id, entry]);
      }
      return Object.fromEntries(entries);
    } catch (error) {
      this.logger?.warn(`[dsh-build-tui] sessionList read failed: ${String(error)}`);
      return undefined;
    }
  }

  readSessionListEntry(sessionId: string): SessionListEntry | undefined {
    const all = this.readSessionList();
    return all !== undefined && Object.hasOwn(all, sessionId) ? all[sessionId] : undefined;
  }

  writeSessionOpened(sessionId: string, at: number): Promise<boolean> {
    if (!validSessionListNumber(at, 'lastOpenedAt')) return Promise.resolve(false);
    return this.writeSessionListFields([{ sessionId, field: 'lastOpenedAt', value: at }]);
  }

  writeSessionSeen(sessionId: string, seq: number): Promise<boolean> {
    if (!validSessionListNumber(seq, 'lastSeenSeq')) return Promise.resolve(false);
    return this.writeSessionListFields([{ sessionId, field: 'lastSeenSeq', value: seq }]);
  }

  writeSessionSeenBatch(seen: ReadonlyMap<string, number>): Promise<boolean> {
    const fields = [...seen].map(([sessionId, value]) => ({ sessionId, field: 'lastSeenSeq' as const, value }));
    if (fields.some(({ value }) => !validSessionListNumber(value, 'lastSeenSeq'))) return Promise.resolve(false);
    return this.writeSessionListFields(fields);
  }

  writeSessionForkSource({ childId, sourceId }: SessionForkSource): Promise<boolean> {
    if (!validForkSource(sourceId, childId)) return Promise.resolve(false);
    return this.writeSessionListFields([{ sessionId: childId, field: 'forkSourceId', value: sourceId }]);
  }

  /**
   * 近似清理（裁「时间戳近似」）：在调用方证明**完整**
   * 列表同步之后，删除本插件自己的陈旧 `sessionList` 条目。
   *
   * 写入走 `mutate` 的 `unset`（`update` 的深合并删不掉陈旧项，这正是
   * `mutate` 存在的理由），并排在与 opened/seen 同一条串行尾上：清理不会越过
   * 先排队的写入重读快照。冲突只重试一次（重读后重算计划， 既有合同）；
   * 任何读/写失败都 fail-open 返回 `[]` —— 删除是**不可逆**动作，宁可留一条
   * 陈旧元数据，也不在证据不足时删。
   *
   * 两个窗口/进程的并发由宿主写协议兜底：`settings.mutate` 在
   * `configEditor.edit` 的同 profile 文件锁内先 reconcile 磁盘、再比对
   * revision（装机 `dsh-config-editor/lib/index.js:72-76`、
   * `dsh-settings/lib/index.js:511`），volatile-only 增量在比对前已热提交
   * （`cordis-plugin-loader/lib/index.js:382-384`）；因此冲突后的重读看到的是
   * 另一窗口刚落盘的新值，重算计划不会再删它。revision 不可得时 `mutate`
   * 拒绝降级为无守卫写（见其注释）。快照集（present/pin/archive）仍是 gather
   * 时点值：并发置顶/归档只会影响窗口选择，不触碰置顶存储或 Session Log。
   * 返回真正提交删除的 id（调用方/测试可观察）。
   */
  pruneSessionList(options: SessionListPruneOptions): Promise<readonly string[]> {
    const write = this.sessionListWriteTail.then(async () => {
      for (let attempt = 0; attempt < 2; attempt += 1) {
        const all = this.readSessionList();
        // A failed read must not be reinterpreted as "nothing is present".
        if (all === undefined) return [];
        const remove = planSessionListPrune(all, { ...options, now: options.now ?? Date.now() });
        if (remove.length === 0) return [];
        try {
          await this.mutate(remove.map((sessionId) => ({
            op: 'unset' as const,
            path: ['sessionList', sessionId],
          })));
          return remove;
        } catch (error) {
          if (attempt === 0 && (error as { code?: unknown } | null)?.code === 'SETTINGS_CONFLICT') continue;
          this.logger?.warn(`[dsh-build-tui] sessionList prune failed: ${String(error)}`);
          return [];
        }
      }
      return [];
    });
    this.sessionListWriteTail = write;
    return write;
  }

  private writeSessionListFields(fields: readonly (SessionListWrite & { sessionId: string })[]): Promise<boolean> {
    if (fields.some(({ sessionId }) => !sessionId)) return Promise.resolve(false);
    const write = this.sessionListWriteTail.then(async () => {
      for (let attempt = 0; attempt < 2; attempt += 1) {
        const all = this.readSessionList();
        // A failed read must not be reinterpreted as an empty writable namespace.
        if (all === undefined) return false;
        const ops: SettingsPathOp[] = [];
        for (const { sessionId, field, value } of fields) {
          const previous = Object.hasOwn(all, sessionId) ? all[sessionId]?.[field] : undefined;
          if (field === 'forkSourceId' && previous !== undefined) return previous === value;
          if (typeof previous === 'number' && typeof value === 'number' && previous >= value) continue;
          ops.push({ op: 'set', path: ['sessionList', sessionId, field], value });
        }
        if (!ops.length) return true;
        try {
          await this.mutate(ops);
          return true;
        } catch (error) {
          if (attempt === 0 && (error as { code?: unknown } | null)?.code === 'SETTINGS_CONFLICT') continue;
          this.logger?.warn(`[dsh-build-tui] sessionList ${fields[0]?.field} write failed: ${String(error)}`);
          return false;
        }
      }
      return false;
    });
    this.sessionListWriteTail = write;
    return write;
  }
}

/**
 * Subscribe to user-settings changes for our own entry. The host emits
 * `settings/document-updated(ns, revision)` whenever an entry's raw config or
 * page policy changes (including after every `settings.update` write), so the
 * plugin refreshes its saved settings view and checks for reduced output noise.
 * Returns the window subscription disposer.
 */
export function watchUserSettings(
  ctx: Context,
  onChange: () => void,
): () => void {
  return ctx.on('settings/document-updated', (ns) => {
    if (String(ns) !== SETTINGS_NS) return;
    onChange();
  });
}

/**
 * 关闭宿主为本插件实例自动
 * 生成的设置页 —— 本插件的设置面是 `/settings` 浮层（settingsPickerEvent），
 * 抑制后宿主 describe 的 `autoGenerate` 视图不再含 `dsh-build` 条目。策略：
 * `configure` 失败（表单服务未就绪 / 实例已有 registered policy）只记 warn、
 * **不阻塞启动**（宿主自动页原样保留是可接受的降级）；返回 disposer 供
 * `ctx.effect` 卸载恢复默认。
 */
export function suppressHostAutoSettingsPage(ctx: Context, logger: Logger): () => void {
  try {
    const disposePage = ctx.settings.configure({ auto: false });
    logger.info('[dsh-build-tui] host auto-generated settings page suppressed (E3)');
    return disposePage;
  } catch (error) {
    logger.warn(
      `[dsh-build-tui] settings.configure({ auto: false }) failed — host auto page stays (non-blocking): ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
    return () => {};
  }
}

function settingsObject(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    ? Object.fromEntries(Object.entries(value))
    : undefined;
}
