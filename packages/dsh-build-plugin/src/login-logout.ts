/**
 * `/logout` 的登出目标集合、删除执行与四行来源矩阵。
 *
 * 目标集合（Target；spec）：scope 为 `llm-pi-ai` 的 record
 * ∪（profile 带 `apiKeyEnv` 且引用 configured 的行）∪（DeepSeek 官方引用行，
 * 引用名取 `llm-deepseek` ns 的 `apiKeyEnv`、缺失回退 schema `credential-ref`
 * 叶子的 `meta.default`）。零行给中性提示；无二次确认。账号行**不**进入本片
 * 的登出集合（`signOut` 是下一片）——分叉点：`buildLogoutTargets` 不读账号
 * 臂，下一片在此追加 account 目标即可，行身份照走 {@link loginRowId}。
 *
 * 「路由读什么就删什么」：profile 带 `apiKeyEnv` 的 provider 其路由读引用
 * （record 被 `apiKeyEnv` 遮蔽， 实测），它的 record **不是**该路由的
 * 登出目标——record 行与引用行对同一 provider 互斥出现。
 *
 * 三分支回收（record 臂；判据全部复用 的现成出口，不写第二套）：
 * - 归属判据 = {@link markerInUserLayer}（只认 user 层标记）；
 * - 「profile 仍是我们写的 `{}`」判据 = {@link profileSectionStrictlyEmpty}；
 * - 分支①/②的 profile/标记 unset 走 {@link LoginProfileEnabler.revoke} ——
 *   同一套语义（绑定取证 revision、SETTINGS_CONFLICT 重放前重跑归属
 *   guard、不过即零写入、事后重读生效值）；分支③零 settings
 *   写入（用户手写的 profile 一个字节不动）。
 *
 * 引用臂四行来源矩阵（逐行；唯一判据是操作后重新 describe 为 configured
 * false，不是 unset 返回成功）：`env` 来源不调用 unset 并如实回报（环境遮
 * 蔽）；`project-env`/`user-env`（.env 回退层）同样不动、报出来源标识；
 * `file` 来源 unset 后必须重新 describe，`.env` 衡位时报新来源标识且**不
 * 得**称「已登出」；`configured: false` 无操作并给中性提示「当前没有该凭
 * 据」。describe 面绝不暴露值（惯例）——「解析为空」用
 * `describe().configured === false` 表达，不经 `resolve()` 把密钥读进插件
 * 内存。
 *
 * （账号行登出， 19）：`AccountView.status === 'credential-stored'`
 * 时账号行进登出集合（第四类目标），登出走 `deepseekAccount.signOut(client)`
 * 宿主删本机 grant 并在后台做服务端吊销（重试是宿主政策， 不受
 * 损），API key 明示保留。它是这条流水线上的**第三个分支**：同一个目标集合
 * 与行身份（与登录列表账号行同构）、同一个「删除后重读实际状态才算数」的
 * 唯一判据；文案不得声称清掉 key 通道、不得把后台吊销说成已完成
 * ——只陈述「本机已移除」。零 TUI 写入（不触 credentials/settings）。
 */
import type { Logger } from '@deepseek-ai/cordis';
import { t } from './i18n.js';
import { PI_AI_NS, loginRowId, readPiAiProfilesChecked, schemaCredentialRefDefault, toLoginRowDto } from './login.js';
import type { LoginRow } from './login.js';
import { LoginProfileEnabler, markerInUserLayer, profileSectionStrictlyEmpty } from './login-profile.js';
import type { LoginRevokeOutcome } from './login-profile.js';
import { accountClientMetadata } from './login-account.js';
import type { AccountViewLike, DeepSeekAccountSeam } from './login-account.js';
import { RESYNC_CONTROL_SEQ } from './types.js';
import type { JsonValue, LoginAttemptPayload, LoginAttemptRow, PresentationEvent } from './types.js';

/** DeepSeek 官方 key 通道的 settings 命名空间（credential-ref 叶子所在 ns）。 */
const DEEPSEEK_OFFICIAL_NS = 'llm-deepseek';
/** DeepSeek 官方 key 通道在行身份 refOrKey 段的稳定 token（引用名会跟随用户改写，不进身份）。 */
const DEEPSEEK_OFFICIAL_CHANNEL = 'official';
/** DeepSeek 官方行的路由 provider 名（与账号行同名的原生 key 通道）。 */
const DEEPSEEK_PROVIDER = 'deepseek';
/**
 * 账号行的行身份（与登录列表账号行同构——`src/login.ts`
 * `buildLoginRows` 的 identity，method 取宿主自报的唯一 method id
 * `browser`， 实测 `methods: [{ id: 'browser' }]`）。登录/登出两表共
 * 用同一行身份。
 */
const ACCOUNT_ROW_IDENTITY = {
  provider: 'deepseek',
  source: 'deepseek-account-platform',
  refOrKey: 'default',
  method: 'browser',
} as const;


/** `ctx.credentials` 的登出面（describe 绝不暴露值；listRecords 可缺席）。 */
export interface LogoutCredentialsSeam {
  listRecords?(): Promise<readonly { key: string }[]>;
  describeRecord(key: string): Promise<{ configured: boolean }>;
  describe(ref: string): Promise<{ configured: boolean; source?: string; writable: boolean }>;
  deleteRecord(key: string): Promise<void>;
  unset(ref: string): Promise<void>;
}

/** `ctx.settings.describe()` 的一条 descriptor（登出面比登录面多读 user/schema）。 */
export interface LogoutSettingsDescriptor {
  ns: string;
  value?: unknown;
  user?: unknown;
  schema?: unknown;
}

/** `ctx.settings` 的登出只读面（删除写入全部经 的 enabler/mutate 路径）。 */
export interface LogoutSettingsSeam {
  describe(): readonly LogoutSettingsDescriptor[];
}

/** 登出目标集合所需的宿主活面（可缺席；缺席走中性降级/空集合/无账号行）。 */
export interface LogoutSurfaceContext {
  credentials?: LogoutCredentialsSeam;
  settings?: LogoutSettingsSeam;
  /**
   * `ctx.deepseekAccount`（账号行登出）；缺席 = 组合未挂账号服务
   * （账号行不成行——signed-out 的组合本就无可登出账号）。
   */
  deepseekAccount?: DeepSeekAccountSeam;
  /** 读失败留痕出口（账号 getState 抛错 ≠ 没有账号凭据：跳过该行并警示）。 */
  logger?: { warn(line: string): void };
}

/**
 * （含协调者追加的 listRecords 同族）：目标状态**读不可确认**的哨兵
 * ——settings describe 或 credentials.listRecords 抛错时抛出。「读不到」
 * 绝不降级成「没有 profile / 没有任何登出目标」：删除面零删除并明确告知，
 * 列表面给中性提示，不静默成空列表。
 */
export class LogoutTargetsUnreadableError extends Error {}


/** 一条登出目标（行身份与登录列表共用 `loginRowId`，Rust 原样回显）。 */
export type LogoutTarget =
  | {
      /** 路由读 record（profile 不带 `apiKeyEnv`）——唯一允许 `deleteRecord` 的一支。 */
      type: 'record';
      recordKey: string;
      provider: string;
      row: LoginRow;
    }
  | {
      /** 路由读引用（profile 带 `apiKeyEnv`，或 DeepSeek 官方 key 通道）。 */
      type: 'reference';
      channel: 'pi-ai-profile' | 'deepseek-official';
      provider: string;
      row: LoginRow;
    }
  | {
      /**
       * 路由读宿主账号 grant（`startSignIn` 经 `session.commit` 落库）——
       * 登出走 `signOut`，零 record/引用写读。
       */
      type: 'account';
      provider: 'deepseek';
      row: LoginRow;
    };

async function describeRecordConfigured(
  credentials: LogoutCredentialsSeam | undefined,
  key: string,
): Promise<boolean | undefined> {
  if (credentials === undefined) return undefined;
  try {
    return (await credentials.describeRecord(key)).configured;
  } catch {
    return undefined;
  }
}

async function describeRefConfigured(
  credentials: LogoutCredentialsSeam | undefined,
  ref: string,
): Promise<boolean | undefined> {
  if (credentials === undefined) return undefined;
  try {
    return (await credentials.describe(ref)).configured;
  } catch {
    return undefined;
  }
}

/** DeepSeek 官方 key 通道的引用名（describe() 字段优先，缺失回退 schema 默认）。 */
function readDeepSeekOfficialRef(settings: LogoutSettingsSeam | undefined): string | undefined {
  if (settings === undefined) return undefined;
  let descriptor: LogoutSettingsDescriptor | undefined;
  try {
    descriptor = settings.describe().find((entry) => entry.ns === DEEPSEEK_OFFICIAL_NS);
  } catch {
    return undefined;
  }
  if (descriptor === undefined) return undefined;
  const raw = asRecord(descriptor.value)?.apiKeyEnv;
  if (typeof raw === 'string' && raw.trim().length > 0) return raw;
  return schemaCredentialRefDefault(descriptor.schema);
}

/**
 * 构建登出目标集合（只读）。与登录列表（`buildLoginRows`）共用同一套行身份
 * 编码与读取路径（`readPiAiProfilesChecked`/`schemaCredentialRefDefault`），
 * 不另写第二套。行序：record 行按 store 键序，引用行按 profile 段键序，DeepSeek
 * 官方行收尾 —— 确定性，跨帧稳定。
 *
 * 读失败（settings describe 或 `listRecords`）**不降级**——抛
 * {@link LogoutTargetsUnreadableError}，删除面零删除、列表面中性提示；
 * 「读不到」绝不等于「没有 profile / 没有任何登出目标」（后者会把被
 * apiKeyEnv 遮蔽的 record 误判为可删，或把读失败静默成空列表）。
 */
export async function buildLogoutTargets(ctx: LogoutSurfaceContext): Promise<LogoutTarget[]> {
  const targets: LogoutTarget[] = [];
  // 三态读取——读失败（readable:false）不得当「没有 profile」用，
  // 否则被 apiKeyEnv 遮蔽的 record 会被误判为登出目标（删错凭据）。
  const profilesRead = readPiAiProfilesChecked(ctx.settings);
  const profiles = profilesRead.profiles;
  if (!profilesRead.readable) {
    throw new LogoutTargetsUnreadableError('settings describe failed; profile state unverifiable');
  }
  // ① scope 为 llm-pi-ai 的 record（profile 带 apiKeyEnv 的 provider 除外——
  //    它的路由读引用，record 被遮蔽，不是登出目标； 13b）。
  if (ctx.credentials?.listRecords !== undefined) {
    let keys: readonly { key: string }[];
    try {
      keys = await ctx.credentials.listRecords();
    } catch (error) {
      // （协调者追加同族）：读失败 ≠ 没有任何登出目标——零删除、由
      // 调用方明确告知状态不可确认，不得静默成空列表。
      throw new LogoutTargetsUnreadableError(`record store listRecords failed: ${errorMessage(error)}`);
    }
    for (const { key } of keys) {
      const slash = key.indexOf('/');
      if (slash <= 0 || slash === key.length - 1) continue;
      if (key.slice(0, slash) !== PI_AI_NS) continue;
      const provider = key.slice(slash + 1);
      if (profiles.get(provider)?.apiKeyEnv !== undefined) continue;
      const configured = await describeRecordConfigured(ctx.credentials, key);
      if (configured === false) continue; // 列表与点击之间已被删 → 无可删目标。
      targets.push({
        type: 'record',
        recordKey: key,
        provider,
        row: {
          identity: { provider, source: PI_AI_NS, refOrKey: provider },
          kind: 'flow',
          label: provider,
          // key 行只陈述「已配置/未配置」；读失败显式「状态未知」。
          status: configured === undefined ? 'unknown' : configured ? 'configured' : 'not-configured',
        },
      });
    }
  }
  // ② profile 带 apiKeyEnv 且引用 configured 的行（引用未配置时该路由本就
  //    不可用，且 record 已被排除 —— 该 provider 不成行）。
  for (const [provider, profile] of profiles) {
    if (profile.apiKeyEnv === undefined) continue;
    if (ctx.credentials === undefined) continue;
    // （partialRefDescribeFails）：扫描期 describe(ref) 抛错 ≠ 引用
    // 不存在——「读不到」不得把该行静默丢掉、再让执行臂报 target_gone；抛
    // 哨兵由调用方给「状态不可确认」（删除面零删除、列表面中性提示）。
    let configured: boolean;
    try {
      configured = (await ctx.credentials.describe(profile.apiKeyEnv)).configured;
    } catch (error) {
      throw new LogoutTargetsUnreadableError(
        `credential describe failed for ${profile.apiKeyEnv}: ${errorMessage(error)}`,
      );
    }
    if (configured !== true) continue;
    targets.push({
      type: 'reference',
      channel: 'pi-ai-profile',
      provider,
      row: {
        identity: { provider, source: PI_AI_NS, refOrKey: provider },
        kind: 'reference',
        label: provider,
        detail: profile.apiKeyEnv,
        status: 'configured',
      },
    });
  }
  // ③ DeepSeek 官方引用行（恒在列——引用未配置时也要能通过它给出
  //    「当前没有该凭据」的中性提示， 12b 的 configured:false 格）。
  const officialRef = readDeepSeekOfficialRef(ctx.settings);
  if (officialRef !== undefined) {
    const configured = await describeRefConfigured(ctx.credentials, officialRef);
    targets.push({
      type: 'reference',
      channel: 'deepseek-official',
      provider: DEEPSEEK_PROVIDER,
      row: {
        identity: { provider: DEEPSEEK_PROVIDER, source: DEEPSEEK_OFFICIAL_NS, refOrKey: DEEPSEEK_OFFICIAL_CHANNEL },
        kind: 'reference',
        label: 'DeepSeek',
        detail: officialRef,
        status: configured === undefined ? 'unknown' : configured ? 'configured' : 'not-configured',
      },
    });
  }
  // ④ DeepSeek 账号行：`AccountView.status === 'credential-stored'`
  //    时才成行（signed-out 无可登出账号）；登出走 signOut，与 record/引用
  //    的删除共用同一目标集合与行身份。getState 读失败 ≠ 没有账号凭据——
  //    跳过该行（删除面少一行是安全侧）并 warn 留痕，不阻断其余登出目标
  //    （fail-closed 哨兵只服务会被**删除**的 record/引用取证）。
  if (ctx.deepseekAccount !== undefined) {
    let view: AccountViewLike;
    try {
      view = await ctx.deepseekAccount.getState();
    } catch (error) {
      ctx.logger?.warn(
        `[dsh-build-tui] logout: account getState failed; account row omitted: ${
          error instanceof Error ? error.message : String(error)
        }`,
      );
      return targets;
    }
    if (view.status === 'credential-stored') {
      targets.push({
        type: 'account',
        provider: DEEPSEEK_PROVIDER,
        row: {
          identity: { ...ACCOUNT_ROW_IDENTITY },
          kind: 'account',
          label: 'DeepSeek',
          status: 'signed-in',
        },
      });
    }
  }
  return targets;
}

/**
 * 构造 `login_attempt` 的 `phase: 'listing'` 全量快照控制事件（登出列表；
 * 与 `buildLoginListingEvent` 同形，emptyHint/title 用登出文案）。零行给
 * 中性 emptyHint；`title` 必填（Rust 对缺省 title 回退渲染 `/login`，登出
 * 列表不能顶着登录标题）。
 */
export function buildLogoutListingEvent(targets: LogoutTarget[], revision: number, filter = ''): PresentationEvent {
  const rows: LoginAttemptRow[] = targets.map((target) => toLoginRowDto(target.row));
  const payload: LoginAttemptPayload = {
    revision,
    phase: 'listing',
    title: t('logout.list.title'),
    list: {
      // Optional presentation hint; older consumers ignore it, absent = login.
      action: 'logout',
      rows,
      filter,
      ...(rows.length === 0 ? { emptyHint: t('logout.list.empty') } : {}),
    },
  };
  return {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'login_attempt',
    payload: payload as unknown as JsonValue,
    control: true,
  };
}

/**
 * （listRecords/settings 读失败同族）：目标状态读不可确认时列表面的
 * 中性降级 —— 一行 command_result（`buildLoginUnavailableEvent` 同款），
 * 不开列表：静默空列表等于谎称「当前没有已配置的凭据」。文案与删除面的
 * 「状态不可确认」同一判据。
 */
export function buildLogoutUnreadableEvent(): PresentationEvent {
  return {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'command_result',
    payload: { text: t('logout.list.unreadable') },
    control: true,
  };
}

/**
 * （listingUnreadableRefresh）：删除**已执行**后的刷新读取失败 →
 * 递增 revision 的 `closed` 帧。Rust 侧只认 `login_attempt` 的 `closed` 关层、
 * 且 `new_revision <= current` 的帧整帧丢弃——所以 revision 必须递增，只推
 * command_result 会把旧「行状态」帧留在屏上。
 */
export function buildLogoutRefreshClosedEvent(revision: number): PresentationEvent {
  return {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'login_attempt',
    payload: { revision, phase: 'closed' } as unknown as JsonValue,
    control: true,
  };
}

/**
 * 删除后刷新读取失败的结果行——措辞与 {@link buildLogoutUnreadableEvent}
 * （首开列表的「未做任何更改」）分流：操作已执行，如实交代「改动已完成但列
 * 表读不到，浮层已关闭」。
 */
export function buildLogoutRefreshUnreadableEvent(): PresentationEvent {
  return {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'command_result',
    payload: { text: t('logout.list.refresh_unreadable') },
    control: true,
  };
}


export interface LogoutExecutorDeps {
  credentials?: LogoutCredentialsSeam;
  settings?: LogoutSettingsSeam;
  /** 的回收执行体（settings 缺席的降级组合可缺席 → 配置半边如实降级）。 */
  enabler?: LoginProfileEnabler;
  /** 账号行登出的执行面（缺席 → 账号行如实报不可用）。 */
  deepseekAccount?: DeepSeekAccountSeam;
  pushResult(text: string, outcome?: 'success' | 'error' | 'warning'): void;
  logger: Logger;
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** 归属取证（判据）：dsh-build 原始 user 层的 `login.autoProfiles.<id>`。 */
function markerOurs(settings: LogoutSettingsSeam | undefined, provider: string): boolean | undefined {
  if (settings === undefined) return undefined;
  try {
    const build = settings.describe().find((entry) => entry.ns === 'dsh-build');
    if (build === undefined) return false;
    return markerInUserLayer(asRecord(asRecord(build.user)?.login), provider);
  } catch {
    return undefined;
  }
}

/** 「profile 仍是自动启用写入的原样 `{}`」（判据）；读失败按改写算（不盲删）。 */
function profileBare(settings: LogoutSettingsSeam | undefined, provider: string): boolean {
  if (settings === undefined) return false;
  try {
    const piAi = settings.describe().find((entry) => entry.ns === PI_AI_NS);
    const section = asRecord(asRecord(piAi?.user)?.providers)?.[provider];
    return section === undefined || profileSectionStrictlyEmpty(section);
  } catch {
    return false;
  }
}

/** revoke 的回报 → 登出 record 臂的最终文案（按 的格逐格映射，不过度声明）。
 * 返回结果而非直接推（回收期重现复检在推送前统一做）。
 *
 * 分支判据只读 `revoke.reason`（闭合判别）—— 此前拿
 * `revoke.message` 与四个 `t()` 结果做等值比较，改文案/换语言/测试替换 message
 * 都会改变业务分类。`message` 自此只作呈现与诊断（兜底格仍逐字转述它）。 */
function reclaimResult(
  revoke: LoginRevokeOutcome,
): { text: string; outcome?: 'success' | 'error' | 'warning' } {
  switch (revoke.reason) {
    case 'unowned':
      return { text: t('logout.record.removed_unowned'), outcome: 'success' };
    case 'ownership_lost':
      // 冲突重放前归属复检不过 → profile 那一笔零提交，按实际结果呈现
      // （绝不报 removed_reclaimed/success）。
      return { text: t('logout.record.reclaim_stopped') };
    case 'profile_kept':
      return { text: t('logout.record.removed_kept') };
    case 'state_unconfirmed':
      // 重放取证读失败 → 对应那一笔零提交，按「状态不可确认」如实
      // 呈现（warning，绝不报 removed_reclaimed/success）。
      return { text: t('logout.record.reclaim_unconfirmed'), outcome: 'warning' };
    default:
      break;
  }
  if (revoke.profileRemoved && revoke.markerRemoved) {
    return { text: t('logout.record.removed_reclaimed'), outcome: 'success' };
  }
  // 继承层补位/半失败等剩余格：record 已删的事实 + 回收未完全确认（逐字转述
  // 的措辞，不二次解释、不报完全成功）。
  return { text: t('logout.record.removed_reclaim_uncertain', { detail: revoke.message }), outcome: 'warning' };
}

/** record 臂：删路由读的那个凭据 + 按 三分支回收 profile/标记。 */
async function logoutRecordTarget(deps: LogoutExecutorDeps, target: Extract<LogoutTarget, { type: 'record' }>): Promise<void> {
  const { credentials } = deps;
  if (credentials === undefined) {
    deps.pushResult(t('logout.unavailable'));
    return;
  }
  // 写前按同一身份重新验证路由——列表扫描之后 apiKeyEnv 可能已变，
  // 「行身份是 record」不证明当前路由仍读 record，凭旧快照删除会删掉已被引
  // 用遮蔽的备用凭据（routeChangedDuringScan）。读失败同样零删除（读不到 ≠
  // 没有），且明确告知「状态不可确认」，不是中性的「没有该凭据」。
  const route = readPiAiProfilesChecked(deps.settings);
  if (!route.readable) {
    deps.pushResult(t('logout.record.state_unverifiable'), 'warning');
    return;
  }
  if (route.profiles.get(target.provider)?.apiKeyEnv !== undefined) {
    deps.pushResult(t('logout.record.route_changed'), 'warning');
    return;
  }
  // 先删凭据（登出的安全主事实），再按归属回收配置半边。
  try {
    await credentials.deleteRecord(target.recordKey);
  } catch (error) {
    deps.logger.warn(
      `[dsh-build-tui] logout: deleteRecord failed for ${target.recordKey}: ${errorMessage(error)}`,
    );
    deps.pushResult(t('logout.record.delete_failed', { message: errorMessage(error) }), 'error');
    return;
  }
  // 唯一判据：删除后重新读取为空（describeRecord configured === false），
  // 不是 deleteRecord 返回成功；读失败按仍在算（同款保守）。
  const after = await describeRecordConfigured(credentials, target.recordKey);
  if (after !== false) {
    deps.pushResult(t('logout.record.still_there'), 'error');
    return;
  }
  // 三分支路由（判据）：无标记 → 零 settings 写入；有标记 → revoke 执行
  // （①整格回收 / ②保留被改写的 profile 只清标记，由 revoke 内部按
  // profileSectionStrictlyEmpty 分派，冲突窗口重放前重跑归属 guard）。
  let result: { text: string; outcome?: 'success' | 'error' | 'warning' };
  const owned = markerOurs(deps.settings, target.provider);
  if (owned === undefined) {
    result = { text: t('logout.record.reclaim_skipped') };
  } else if (!owned) {
    result = { text: t('logout.record.removed_unowned'), outcome: 'success' };
  } else if (deps.enabler === undefined) {
    result = { text: t('logout.record.reclaim_skipped') };
  } else {
    const bare = profileBare(deps.settings, target.provider);
    deps.logger.info(
      `[dsh-build-tui] logout: reclaiming ${target.provider} (profile ${bare ? 'bare' : 'rewritten'})`,
    );
    result = reclaimResult(await deps.enabler.revoke(target.provider));
  }
  // 报结果前重新确认——删除/回收的异步窗口里独立写者可能把 record
  // 写回，「某时刻删成」不是最终仍为空的证明（recordReappearsDuringReclaim）；
  // 读失败按仍在算（同款保守），都不得沿用删除前的判定报成功。
  const post = await describeRecordConfigured(credentials, target.recordKey);
  if (post !== false) {
    deps.pushResult(t('logout.record.reappeared'), 'warning');
    return;
  }
  deps.pushResult(result.text, result.outcome);
}

/**
 * 现读引用名的三态`read` = settings 可读（`ref` 仍可能为
 * undefined = 明确无绑定）；`unreadable` = settings 读失败——绝不当「目标
 * 不存在」。列表打开后用户可能改写 apiKeyEnv；官方行回退 schema 默认。
 */
function resolveReferenceNameChecked(
  settings: LogoutSettingsSeam | undefined,
  target: Extract<LogoutTarget, { type: 'reference' }>,
): { state: 'read'; ref: string | undefined } | { state: 'unreadable' } {
  if (target.channel === 'pi-ai-profile') {
    const read = readPiAiProfilesChecked(settings);
    if (!read.readable) return { state: 'unreadable' };
    return { state: 'read', ref: read.profiles.get(target.provider)?.apiKeyEnv };
  }
  if (settings === undefined) return { state: 'read', ref: undefined };
  let descriptor: LogoutSettingsDescriptor | undefined;
  try {
    descriptor = settings.describe().find((entry) => entry.ns === DEEPSEEK_OFFICIAL_NS);
  } catch {
    return { state: 'unreadable' };
  }
  if (descriptor === undefined) return { state: 'read', ref: undefined };
  const raw = asRecord(descriptor.value)?.apiKeyEnv;
  if (typeof raw === 'string' && raw.trim().length > 0) return { state: 'read', ref: raw };
  return { state: 'read', ref: schemaCredentialRefDefault(descriptor.schema) };
}

/** 引用臂：四行来源矩阵逐行处理（env 不写 / .env 层不写 / file unset 后重读 / 未配置中性提示）。 */
async function logoutReferenceTarget(
  deps: LogoutExecutorDeps,
  target: Extract<LogoutTarget, { type: 'reference' }>,
): Promise<void> {
  const { credentials } = deps;
  if (credentials === undefined) {
    deps.pushResult(t('logout.unavailable'));
    return;
  }
  const resolved = resolveReferenceNameChecked(deps.settings, target);
  if (resolved.state === 'unreadable') {
    // （referencePreflightSettingsFails）：执行前的读取失败是「状态
    // 不可确认，未做任何更改」，不是「目标已不存在」。
    deps.logger.warn('[dsh-build-tui] logout: reference preflight read failed; state unverifiable');
    deps.pushResult(t('logout.record.state_unverifiable'), 'warning');
    return;
  }
  const ref = resolved.ref;
  if (ref === undefined) {
    deps.pushResult(t('logout.target_gone'));
    return;
  }
  let configured: boolean | undefined;
  let source: string | undefined;
  try {
    const info = await credentials.describe(ref);
    configured = info.configured;
    source = info.source;
  } catch (error) {
    deps.logger.warn(`[dsh-build-tui] logout: describe failed for ${ref}: ${errorMessage(error)}`);
    deps.pushResult(t('logout.ref.read_failed', { message: errorMessage(error) }), 'error');
    return;
  }
  if (configured !== true) {
    // configured:false → 无操作，中性提示（矩阵第四行）。
    deps.pushResult(t('logout.ref.not_configured'));
    return;
  }
  if (source === 'env') {
    // env 来源：环境遮蔽，不调用 unset，如实回报。
    deps.pushResult(t('logout.ref.env', { source }));
    return;
  }
  if (source === 'project-env' || source === 'user-env') {
    // .env 回退层：不在托管文档里，unset 是空操作 —— 不发、报出来源标识
    //（describe().source 是宿主的层 id，不含路径）。
    deps.pushResult(t('logout.ref.envfile', { source }));
    return;
  }
  if (source !== 'file') {
    // 其余/未知来源：同样不动，报事实（宿主扩展新来源层时不得盲删）。
    deps.pushResult(t('logout.ref.external', { source: source ?? '' }));
    return;
  }
  // file 来源：unset 后必须重新 describe —— `.env`/继承层补位时报新来源
  // 标识且不得称「已登出」（矩阵第二/三行）。
  try {
    await credentials.unset(ref);
  } catch (error) {
    deps.logger.warn(`[dsh-build-tui] logout: unset failed for ${ref}: ${errorMessage(error)}`);
    deps.pushResult(t('logout.ref.unset_failed', { message: errorMessage(error) }), 'error');
    return;
  }
  let afterConfigured: boolean | undefined;
  let afterSource: string | undefined;
  try {
    const after = await credentials.describe(ref);
    afterConfigured = after.configured;
    afterSource = after.source;
  } catch {
    // 读不到事后状态 → 不把 unset 成功说成移除成功。
    deps.pushResult(t('logout.ref.unconfirmed'));
    return;
  }
  // unset 只证明「这个引用没了」——路由的事后判据必须**重新解析当前
  // 绑定**：操作期间换到别的引用（referenceChangedDuringUnset）时路由可能仍
  // 可用，绝不报「已登出」；绑定消失（含 settings 读失败，读不到 ≠ 没有）
  // 同样无法证明路由已登出 → 中性「未视为已登出」。
  // （changedBindingEmptyOldBackfills）：换绑分支的最终判定使用
  // **新绑定的现读结果**——新绑定为空 → 已登出成立（旧引用的外部补位只作
  // 附加说明，不覆盖结论）；不得再按旧引用的 afterConfigured/afterSource 分流。
  const current = resolveReferenceNameChecked(deps.settings, target);
  if (current.state === 'unreadable') {
    deps.pushResult(t('logout.ref.unconfirmed'));
    return;
  }
  const currentRef = current.ref;
  if (currentRef !== ref) {
    if (currentRef !== undefined) {
      let nowConfigured: boolean;
      let nowSource: string | undefined;
      try {
        const now = await credentials.describe(currentRef);
        nowConfigured = now.configured;
        nowSource = now.source;
      } catch {
        // 新绑定的状态读不到：同样不把「旧引用已删」提升为「路由已登出」。
        deps.pushResult(t('logout.ref.binding_changed', { ref }));
        return;
      }
      if (nowConfigured !== false) {
        deps.logger.info(
          `[dsh-build-tui] logout: route rebind ${ref} -> ${currentRef} (source ${nowSource ?? 'unknown'}) still configured; not signed out`,
        );
        deps.pushResult(t('logout.ref.binding_changed', { ref }));
        return;
      }
      // 新绑定现读为空 → 路由事后确实无凭据，已登出成立；旧引用的外部补位
      //（局面：.env 层把旧引用补回）只作附加说明。
      if (afterConfigured === false) {
        deps.pushResult(t('logout.ref.removed', { ref }), 'success');
      } else {
        deps.pushResult(t('logout.ref.rebound_removed', { ref, source: afterSource ?? '' }), 'success');
      }
      return;
    }
    deps.pushResult(t('logout.ref.unconfirmed'));
    return;
  }
  if (afterConfigured === false) {
    deps.pushResult(t('logout.ref.removed', { ref }), 'success');
    return;
  }
  deps.pushResult(t('logout.ref.backfill', { source: afterSource ?? '' }));
}

/**
 * 账号臂：`signOut(client)` 删本机 grant（宿主在后台做服务端吊销，重试是
 * 宿主政策， 不受损；API key 明示保留）。零 TUI 写入——本分支不触
 * credentials/settings（API key 引用逐字不被触碰，测试以 tripwire 断言）。
 * 唯一判据是操作后重读实际状态（同款），signOut 返回值不作数：
 * - 重读 signed-out → 「本机已移除」；只陈述本机事实——服务端吊销只说
 *   「宿主在后台处理」，不得说成已完成；API key 保留，绝不声称清掉 key 通道；
 * - 重读仍 credential-stored → 如实报「未能移除」（error）；
 * - 重读失败 → 状态不可确认（warning，不谎称已登出）。
 */
async function logoutAccountTarget(deps: LogoutExecutorDeps): Promise<void> {
  const account = deps.deepseekAccount;
  if (account === undefined) {
    deps.pushResult(t('logout.unavailable'));
    return;
  }
  try {
    await account.signOut(accountClientMetadata());
  } catch (error) {
    deps.logger.warn(`[dsh-build-tui] logout: account signOut failed: ${errorMessage(error)}`);
    deps.pushResult(t('logout.account.failed', { message: errorMessage(error) }), 'error');
    return;
  }
  let after: AccountViewLike;
  try {
    after = await account.getState();
  } catch (error) {
    deps.logger.warn(`[dsh-build-tui] logout: account state re-read failed: ${errorMessage(error)}`);
    deps.pushResult(t('logout.account.unconfirmed'), 'warning');
    return;
  }
  if (after.status !== 'signed-out') {
    deps.pushResult(t('logout.account.still_there'), 'error');
    return;
  }
  deps.pushResult(t('logout.account.removed'), 'success');
}

/**
 * 执行一次登出：按行 id 对**现算**的目标集合定位（列表打开后状态可能已变；
 * 行身份两表共用 `loginRowId`），record 臂走三分支回收、引用臂走四行来源
 * 矩阵、账号臂走 `signOut`。反馈经 `pushResult` 单一呈现（调用方的
 * execute 结算空手， 同因）。
 */
export async function runLogout(deps: LogoutExecutorDeps, rowId: string): Promise<void> {
  let targets: LogoutTarget[];
  try {
    targets = await buildLogoutTargets(deps);
  } catch (error) {
    if (error instanceof LogoutTargetsUnreadableError) {
      // （含 listRecords 同族）：状态读不可确认 → 零删除，明确告知
      // 「状态不可确认，未做任何删除」——不是中性的「没有该凭据/目标」。
      deps.logger.warn(`[dsh-build-tui] logout: target state unverifiable: ${errorMessage(error)}`);
      deps.pushResult(t('logout.record.state_unverifiable'), 'warning');
      return;
    }
    deps.logger.warn(`[dsh-build-tui] logout: target scan failed: ${errorMessage(error)}`);
    deps.pushResult(t('logout.target_gone'));
    return;
  }
  const target = targets.find((candidate) => loginRowId(candidate.row.identity) === rowId);
  if (target === undefined) {
    deps.pushResult(t('logout.target_gone'));
    return;
  }
  if (target.type === 'record') await logoutRecordTarget(deps, target);
  else if (target.type === 'reference') await logoutReferenceTarget(deps, target);
  else await logoutAccountTarget(deps);
}
