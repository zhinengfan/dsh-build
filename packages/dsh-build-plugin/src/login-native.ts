/**
 * 原生适配器优先的映射行（DeepSeek key 通道）+ 差集守卫。
 *
 * 规则（「原生适配器优先」；spec）：
 * 只要某家 provider 有 DSH 自己的原生模型适配器，`/login` 就走原生那条路
 * （写凭据引用），绝不静默退化走 pi-ai 搬运层。宿主不提供「原生适配器/
 * 可登录性」元数据（Alternatives 已裁：从 seam 推导是样本过度推广），所以
 * 本模块只登记**逐 provider 已取证**的映射表，每行三项启动核对，任一对不上
 * → 停用该行并响亮失败（诊断点名行/字段，{@link buildNativeLoginRows}）。
 *
 * 本片登记两行（只把 **key 通道** 做成可登列表行；账号臂的
 * `startSignIn`/`watch`/`signOut` 是，本片只在表里登记核对项与已
 * 参数）：
 * - **DeepSeek key 通道**：路由 `deepseek-official`（`dsh-llm-deepseek`）、
 *   引用 ref 取 `ctx.settings.describe()` ns `llm-deepseek` 的 `apiKeyEnv`
 *   （生效值优先，缺失回退 schema `credential-ref` 叶子的 `meta.default`，
 *   实测 `DEEPSEEK_API_KEY`）、pi-ai 目录 id `deepseek`。列表行身份
 *   与 登出官方行同构（`llm-deepseek/official`）——登录/登出两表共用
 *   同一行身份。
 * - **DeepSeek 账号通道**：路由 `deepseek-account`（宿主挂载即无条件注册）、
 *   seam flow `deepseek-account-platform/default`、`ctx.deepseekAccount`
 *   服务在场；`loginSource: 'web'` 为 值， 接管。
 *
 * 差集守卫：`ctx.llm.listProviders` 减去 pi-ai 目录（seam flow
 * key 的 `llm-pi-ai/<id>` 段）与本表已登记的全部路由，非空即有新原生路由
 * 被静默——实现为可从测试调用的纯函数（{@link unclaimedNativeRoutes}），
 * 断言不写死在启动路径上。
 *
 * 三项核对失败 ≠ 退回 pi-ai：停用就是停用（key 行不出现在登录列表；账号
 * 行由调用方经 {@link dropNativeDisabledRows} 从 seam 行里摘除），
 * 停用对用户可见（{@link nativeDisabledNotices} 折成一行 warning
 * command_result，点名行/字段），响亮失败同时留在诊断日志里点名
 * 失败的那一行/字段（i18n `login.native.check_failed`； / 起，
 * 官方 ns 的 credential-ref 叶子计数是**独立核对**——可证 ≠1 即停用，生效
 * 值在场也绕不过（{@link readOfficialKeyRef} 唯一实现），诊断点名实测叶子
 * 数量，i18n `login.native.ref_leaves`）。
 */
import { t } from './i18n.js';
import { DEEPSEEK_OFFICIAL_NS, loginRowFlowKey, readOfficialKeyRef, readPiAiProfiles } from './login.js';
import type { LoginCredentialsSeam, LoginRow, LoginSettingsSeam } from './login.js';

/** key 通道行身份 refOrKey 段的稳定 token（引用名跟随用户改写，不进身份）。 */
const DEEPSEEK_OFFICIAL_CHANNEL = 'official';
/** DeepSeek 的 pi-ai 目录 id（key 通道第三核对项）。 */
const DEEPSEEK_CATALOG_ID = 'deepseek';
/** DeepSeek 行身份的 provider 段（key 通道与账号通道同名）。 */
const DEEPSEEK_PROVIDER = 'deepseek';
/** 账号通道的 seam flow key（`src/login.ts` ACCOUNT_FLOW_KEY 同值）。 */
const DEEPSEEK_ACCOUNT_FLOW_KEY = 'deepseek-account-platform/default';


export type NativeChannel = 'key' | 'account';

/** 逐 provider 的可证映射行（每一项都是启动核对的对象）。 */
export interface NativeProviderEntry {
  channel: NativeChannel;
  /** 模型路由名（`ctx.llm.listProviders()` 的 id 段）。 */
  route: string;
  /** key 通道：引用所在 settings 命名空间。 */
  ns?: string;
  /** key 通道：pi-ai 目录 id。 */
  catalogId?: string;
  /** 账号通道：seam flow key（挂载即注册）。 */
  flowKey?: string;
  /**
   * 账号通道入场参数（`'web'`）。本片不实现
   * `startSignIn`（接管），参数在表里钉死备好。
   */
  loginSource?: 'web';
}

/** 已取证映射表（新增原生适配器 = 在此加行 + 补核对项；未登记的路由由
 * 差集守卫检出， 13f）。 */
export const NATIVE_PROVIDER_ENTRIES: readonly NativeProviderEntry[] = [
  {
    channel: 'key',
    route: 'deepseek-official',
    ns: DEEPSEEK_OFFICIAL_NS,
    catalogId: DEEPSEEK_CATALOG_ID,
  },
  {
    channel: 'account',
    route: 'deepseek-account',
    flowKey: DEEPSEEK_ACCOUNT_FLOW_KEY,
    loginSource: 'web',
  },
];


/** 核对所需的宿主活面（duck 型；全部可缺席——缺席即核对不过，停用）。 */
export interface NativeCheckSurface {
  /** `ctx.llm`（路由注册表；`listProviders` 缺席 = 无法核对路由）。 */
  llm?: { listProviders?(): readonly { id: string }[] };
  /** `ctx.authorization`（seam flow 注册表；pi-ai 目录 id 的可观测代理）。 */
  authorization?: { list(): readonly { key: string }[] };
  settings?: LoginSettingsSeam;
  /** `ctx.deepseekAccount`（账号通道服务在场性；本片只验存在）。 */
  deepseekAccount?: unknown;
}

/** 核对失败的字段 token（诊断点名用；key 通道 route/ref/catalog，账号通道
 * service/flow/route）。 */
export type NativeCheckField = 'route' | 'ref' | 'catalog' | 'service' | 'flow';

export interface NativeEntryCheck {
  entry: NativeProviderEntry;
  ok: boolean;
  failed: NativeCheckField[];
  /** key 通道：解析出的引用名（ref 核对通过才有；写入前仍须现读）。 */
  ref?: string;
  /** key 通道：官方 ns schema 的 credential-ref 实测叶子数（
   * 可证且 ≠1 时携带——停用诊断点名它；schema 不可得时不携带）。 */
  refLeafCount?: number;
  refInvalid?: true;
}

function seamFlowKeys(surface: NativeCheckSurface): readonly string[] {
  try {
    return surface.authorization?.list().map((entry) => entry.key) ?? [];
  } catch {
    return [];
  }
}

function providerRoutes(surface: NativeCheckSurface): readonly string[] {
  try {
    return surface.llm?.listProviders?.().map((provider) => provider.id) ?? [];
  } catch {
    return [];
  }
}

/**
 * 三项启动核对（纯函数；逐行独立核对，任一项对不上 → 该行 `ok: false` 且
 * `failed` 点名字段。读 seam 抛错按对不上算——停用比带病上线安全）。
 */
export function checkNativeEntries(surface: NativeCheckSurface): NativeEntryCheck[] {
  const routes = providerRoutes(surface);
  const flowKeys = seamFlowKeys(surface);
  return NATIVE_PROVIDER_ENTRIES.map((entry): NativeEntryCheck => {
    const failed: NativeCheckField[] = [];
    let ref: string | undefined;
    let refLeafCount: number | undefined;
    let refInvalid: true | undefined;
    // 核对一：路由仍注册（listProviders 缺席/抛错 = 无法证明在注册）。
    if (!routes.includes(entry.route)) failed.push('route');
    if (entry.channel === 'key') {
      // 核对二（重构）：行资格 = 「官方 ns schema 的
      // credential-ref 叶子恰好一个」的独立计数核对 + 引用名可解析——两者
      // 都在 readOfficialKeyRef（唯一实现）：生效值在场也绕不过计数（实测
      // 双叶一 default 时官方默认展开会自动填出生效值），schema 不可得按
      // 已取证的单叶合同放行（合同与理由见该函数）。可证 ≠1 → ref 核对
      // 失败，实测叶子数随诊断点名。
      const official = readOfficialKeyRef(surface.settings, entry.ns ?? '');
      if (!official.eligible) failed.push('ref');
      if (official.leafCount !== undefined && official.leafCount !== 1) refLeafCount = official.leafCount;
      ref = official.ref;
      refInvalid = official.refInvalid;
      // 核对三：pi-ai 目录 id 仍在（seam flow key `llm-pi-ai/<id>` 是目录
      // id 的可观测代理——flow 按 catalog provider 注册）。
      if (!flowKeys.includes(`llm-pi-ai/${entry.catalogId ?? ''}`)) failed.push('catalog');
    } else {
      // 账号通道三项：服务在场 / seam flow 仍注册 / 路由仍注册。
      if (surface.deepseekAccount === undefined) failed.push('service');
      if (entry.flowKey !== undefined && !flowKeys.includes(entry.flowKey)) failed.push('flow');
    }
    return {
      entry,
      ok: failed.length === 0,
      failed,
      ...(ref === undefined ? {} : { ref }),
      ...(refLeafCount === undefined ? {} : { refLeafCount }),
      ...(refInvalid === undefined ? {} : { refInvalid }),
    };
  });
}


export interface NativeRowsDeps extends NativeCheckSurface {
  /** 引用 configured 状态的 describe 面（可缺席；缺席/读失败 → 该行显式「状态未知」）。 */
  credentials?: LoginCredentialsSeam;
  /** 响亮失败的出口（停用行必留痕：点名行/字段；缺席时静默丢弃不可接受）。 */
  logger: { error(line: string): void };
}

/** 停用行（调用方照此响亮失败；`refLeafCount` 仅计数核对失败时携带——
 * deepEqual 友好：不适用时键整体缺席）。 */
export interface NativeDisabledEntry {
  route: string;
  failed: NativeCheckField[];
  refLeafCount?: number;
  refInvalid?: true;
}

export interface NativeRowsResult {
  /** 核对全过的行（当前只有 key 通道；账号行由 buildLoginRows 从 seam flow
   * 产出，本模块不重复产出行）。 */
  rows: LoginRow[];
  /** 停用行及其失败字段（调用方照此响亮失败）。 */
  disabled: NativeDisabledEntry[];
}

async function describeRefConfigured(
  credentials: LoginCredentialsSeam | undefined,
  ref: string,
): Promise<boolean | undefined> {
  if (credentials === undefined) return undefined;
  try {
    return (await credentials.describe(ref)).configured;
  } catch {
    return undefined;
  }
}

/**
 * 停用诊断的统一文案（logger 与用户可见 notice 同键）：计数核对失败时点名实测叶子数量；其余字段失败走 `login.native.check_failed` 点名
 * 行/字段。两类失败并存时两句都给，不丢字段。
 */
export function nativeDisabledText(entry: NativeDisabledEntry): string {
  if (entry.refInvalid) {
    const base = t('login.native.ref_invalid', { row: entry.route });
    const rest = entry.failed.filter((field) => field !== 'ref');
    return rest.length === 0 ? base : `${base} ${t('login.native.check_failed', { row: entry.route, fields: rest.join(', ') })}`;
  }
  if (entry.refLeafCount === undefined) {
    return t('login.native.check_failed', { row: entry.route, fields: entry.failed.join(', ') });
  }
  const base = t('login.native.ref_leaves', { row: entry.route, count: entry.refLeafCount });
  const rest = entry.failed.filter((field) => field !== 'ref');
  return rest.length === 0 ? base : `${base} ${t('login.native.check_failed', { row: entry.route, fields: rest.join(', ') })}`;
}

/**
 * 核对映射表并产出登录列表的原生行（只读活面 + 响亮失败）。核对不过的行
 * **不出现在列表**（停用），并经 `logger.error` 点名失败的行/字段——绝不
 * 静默退化走 pi-ai 搬运层。行序确定性：key 通道行固定收尾。
 */
export async function buildNativeLoginRows(surface: NativeRowsDeps): Promise<NativeRowsResult> {
  const checks = checkNativeEntries(surface);
  const rows: LoginRow[] = [];
  const disabled: NativeDisabledEntry[] = [];
  for (const check of checks) {
    if (!check.ok) {
      const entry: NativeDisabledEntry = {
        route: check.entry.route,
        failed: [...check.failed],
        ...(check.refLeafCount === undefined ? {} : { refLeafCount: check.refLeafCount }),
        ...(check.refInvalid === undefined ? {} : { refInvalid: check.refInvalid }),
      };
      // 响亮失败：诊断点名失败的那一行/字段（计数核对失败点名实测叶子数）。
      surface.logger.error(nativeDisabledText(entry));
      disabled.push(entry);
      continue;
    }
    if (check.entry.channel !== 'key' || check.ref === undefined) continue;
    const configured = await describeRefConfigured(surface.credentials, check.ref);
    rows.push({
      identity: {
        provider: DEEPSEEK_PROVIDER,
        source: DEEPSEEK_OFFICIAL_NS,
        refOrKey: DEEPSEEK_OFFICIAL_CHANNEL,
      },
      kind: 'reference',
      label: 'DeepSeek',
      detail: check.ref,
      // key 行只陈述「已配置/未配置」；describe 读失败或 seam 缺席是显式的
      // 「状态未知」，绝不冒充未配置。
      status: configured === undefined ? 'unknown' : configured ? 'configured' : 'not-configured',
    });
  }
  // Invalid pi-ai references stay shadowing bindings; never offer their flow
  // as a fallback. Reuse the existing visible disabled-row notice channel.
  for (const [provider, profile] of readPiAiProfiles(surface.settings)) {
    if (!profile.refInvalid) continue;
    const entry: NativeDisabledEntry = { route: `llm-pi-ai/${provider}`, failed: ['ref'], refInvalid: true };
    surface.logger.error(nativeDisabledText(entry));
    disabled.push(entry);
  }
  return { rows, disabled };
}


/**
 * 按核对结果摘除被停用的 seam 行：账号行由 `buildLoginRows` 从
 * seam flow 产出，本模块对它只有核对权没有产出权——核对不过时调用方用本
 * 函数把对应账号行从合并列表里摘掉；否则「路由不在而服务+flow 在」的局面
 * 里账号行仍可登，而 `/model` 里选不到该路由——正是 9 点名要杜绝的
 * 「登录了但选不到/用不了」。key 通道行本就只由本模块产出（核对不过不产
 * 出），无行可摘；映射经路由名 → 表项 `flowKey`，只摘 `kind: 'account'`
 * 且 flowKey 命中的行。
 */
export function dropNativeDisabledRows(
  rows: readonly LoginRow[],
  disabled: NativeRowsResult['disabled'],
): LoginRow[] {
  const disabledFlowKeys = new Set<string>();
  for (const entry of disabled) {
    const matched = NATIVE_PROVIDER_ENTRIES.find((candidate) => candidate.route === entry.route);
    if (matched?.flowKey !== undefined) disabledFlowKeys.add(matched.flowKey);
  }
  if (disabledFlowKeys.size === 0) return [...rows];
  return rows.filter((row) => !(row.kind === 'account' && disabledFlowKeys.has(loginRowFlowKey(row))));
}

/** 停用行的用户可见呈现：接线层逐条折成一行 warning
 * `command_result`——点名被停用的行（路由名）与失败字段（原因）。停用不
 * 得只进 logger：那等于「行悄悄消失，无解释」。 */
export interface NativeDisabledNotice {
  text: string;
  outcome: 'warning';
}

export function nativeDisabledNotices(disabled: NativeRowsResult['disabled']): NativeDisabledNotice[] {
  return disabled.map((entry) => ({
    text: nativeDisabledText(entry),
    outcome: 'warning' as const,
  }));
}


/**
 * seam flow key（`llm-pi-ai/<id>`）→ pi-ai 目录 id 集（差集守卫的「pi-ai
 * 目录」可观测来源；flow 按 catalog provider 注册）。
 */
export function piAiCatalogIdsFromSeam(entries: readonly { key: string }[]): string[] {
  const ids: string[] = [];
  for (const { key } of entries) {
    const slash = key.indexOf('/');
    if (slash <= 0) continue;
    if (key.slice(0, slash) !== 'llm-pi-ai') continue;
    ids.push(key.slice(slash + 1));
  }
  return ids;
}

/**
 * 差集守卫：`ctx.llm.listProviders()` 减去 pi-ai 目录与本表已登记的全部
 * 路由（key 通道 + 账号通道——「本表已登记的账号路由」连同 key 路由一起
 * 由表扣除）。返回的每一条都是一个**未被映射表覆盖的原生路由**：宿主新增
 * 原生适配器时非空，测试据此变红并点名该路由名。
 */
export function unclaimedNativeRoutes(
  routes: readonly string[],
  piAiCatalogIds: readonly string[],
  entries: readonly NativeProviderEntry[] = NATIVE_PROVIDER_ENTRIES,
): string[] {
  const known = new Set<string>(piAiCatalogIds);
  for (const entry of entries) known.add(entry.route);
  return routes.filter((route) => !known.has(route));
}
