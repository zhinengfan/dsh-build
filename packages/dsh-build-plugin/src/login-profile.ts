/**
 * 登录成功自动启用（三条门槛 + 三笔写入四格半成功矩阵）。
 *
 * 只适用于 **pi-ai flow 臂**（`ctx.authorization` 的 `llm-pi-ai/<id>` flow，
 * kind `'flow'`）：登录结算 `authorized` 且三条门槛全过时，写最小 profile
 * `llm-pi-ai.providers.<id> = {}`（启用路由）+ 归属标记
 * `dsh-build.login.autoProfiles.<id> = true`（/logout 回收的判据）。
 * **账号臂不适用**：账号行（`deepseek-account-platform/default`）成功即路由
 * 可用（宿主原生注册），零 TUI 写入、无 profile、无标记、无矩阵——调用方
 * （LoginBridge 成功路径）只对 pi-ai flow 行调进本模块，本模块再按
 * `flowKey` 前缀防御一次；reference 臂（写引用）根本不进 begin 管道。
 *
 * 三条门槛（「登录成功启用」；逐条反例在
 * tests/login-autoenable.test.ts）：
 * ① `authorized` 来自**本次发起**的 `begin()` —— 结构性保证：只在桥自己
 *   `begin()` resolve 的 `finalize('authorized')` 分支调用，绝不订阅
 *   `authorization/settled`（该事件只带 key 无尝试身份，别人的 settled
 *   不触发任何写入）；
 * ② **只有「此前不存在」才自动启用** —— `begin()` 之前的基线读
 *   `describeRecord.configured === false`。 把
 *   早期的「此前不存在**或值不同**」收窄成这一条：宿主
 *   `credentials/record-updated` 对**同值** `modifyRecord` 也发出
 *   （credentials-local 的 modifyRecord 无值比较、写后无条件 notify——
 *   偏差 #2 的「事件等价于值变化」前提被宿主源码直接否定），事件不能当
 *   「值不同」的实证；而「值是否不同」无法安全验证——比较值就得把密钥读
 *   进插件内存，违反 secret 单通道。基线读失败（undefined）→ **fail-closed
 *   零自动写**，如实呈现（不猜）；
 * ③ **写前重读** profile 仍不存在该 provider 键 —— 写前现读
 *   `describe()` 的生效值（不是列表时刻的旧快照）。
 *
 * 三笔写入无共同事务（① credential record 由宿主 flow 写、我们只观察），
 * 四格半成功矩阵逐格文案与恢复动作，任何一格都不报成完全成功/完全失败：
 * - 全成 → success「该凭据已写入，已为你启用该路由」（不说「你已登录」）；
 * - ①成②败 → neutral「凭据已写入，启用未成功」（不写标记——不落假账）；
 * - ②成③败 → neutral「已写入并已启用，启用记录未落笔」（**不回滚** profile
 *   TUI 不持回滚政策；后果如实告知）；
 * - ①失败（authorized 却未能确认 record）→ error「未能确认写入，未启用」。
 * `SETTINGS_CONFLICT`：重读 revision → 重放**恰好一次** → 再失败如实报错
 * （不静默）。撤销自动启用（`revoke`）用 mutate 的 unset 路径 op 删键——
 * `update` 深合并删不掉键，`replace` 会整段重置 ns 的全部 volatile 字段
 * （对 dsh-build 会波及用户语言/启动等设置），unset 恰好删那一格。
 *
 * 撤销的归属证明：unset 删的是**整格** profile，
 * 不证明归属就删会删掉用户手写的字段——所以 `revoke` 先读**原始 user 层**：
 * 归属标记不在 → 不是我们自动启用的，零写入只如实告知；标记在但 profile
 * 段被改写（与 `{}` 严格深比较，判据与 /logout 三分支共用
 * {@link profileSectionStrictlyEmpty}）→ 不动 profile、只清标记、如实呈现。
 * 检查与写入绑定**同一 revision**；`SETTINGS_CONFLICT` 重放前**重跑**归属
 * 检查（不是盲重读后 unset）。删除后**重读生效值**：宿主 unset 在继承层有
 * 值时是「写回继承值」而非删键，操作成功 ≠ 移除成功——仍 configured 就
 * 不得报 removed /「已移除」。
 */
import type { Logger } from '@deepseek-ai/cordis';
import { t } from './i18n.js';

/** pi-ai 适配器的 settings 命名空间（与 src/login.ts 的 PI_AI_NS 同值；
 * 独立声明避免模块环——本模块只依赖 i18n）。 */
const PI_AI_NS = 'llm-pi-ai';
/** 本插件自己的 settings 命名空间（归属标记所在；src/config/user-settings.ts 的 SETTINGS_NS）。 */
const DSH_BUILD_NS = 'dsh-build';

/**
 * `ctx.settings` 的写面 duck 型（宿主 dsh-settings 公开面子集； ——
 * 公开面没有 `get(ns)`，读取一律走 `describe()`，`value` 是含 default 与
 * 用户覆写的生效值，`revision` 是 SETTINGS_CONFLICT 判据）。
 */
export interface LoginProfileSettingsSeam {
  describe(): readonly {
    ns: string;
    value?: unknown;
    user?: unknown;
    revision?: number;
  }[];
  update(ns: string, patch: object, expectedRevision?: number): Promise<void>;
  mutate(
    ns: string,
    ops: readonly { op: 'set' | 'unset'; path: readonly string[]; value?: unknown }[],
    expectedRevision?: number,
  ): Promise<void>;
}

/** 一次 authorized 结算递给自动启用的输入（全部由 LoginBridge 观测取证）。 */
export interface LoginAutoEnableInput {
  /** 本次尝试的 seam key（`llm-pi-ai/<catalogId>`；同时也是 credential record key）。 */
  flowKey: string;
  /** pi-ai 目录 id（行身份的 refOrKey 段）。 */
  catalogId: string;
  /**
   * `begin()` 前的基线读：该 record 是否已 configured。门槛②的唯一证据——
   * `false`（此前不存在）才自动启用；`true`（原样已在）不写；读失败
   * `undefined` → fail-closed 零自动写（undefined 不是保守放行）。
   */
  baselineConfigured: boolean | undefined;
  /** authorized 后现读：该 record 是否仍 configured。 */
  nowConfigured: boolean | undefined;
}

/** 自动启用的裁决输出（文案随四格矩阵走；桥直接呈现）。 */
export interface LoginAutoEnableOutcome {
  /** true = 至少 profile 落笔（全成或 ②成③败）；false = 门槛未过或写入未成功。 */
  enabled: boolean;
  /** settled 帧 + command_result 的最终文案（桥用它覆盖默认成功文案）。 */
  message: string;
  tone: 'success' | 'neutral' | 'error';
}

/**
 * 撤销自动启用的**语义**结果（闭合判别）：调用方按它分派
 * 业务分支，**不再比较本地化 message** —— 改文案、换语言、测试替换 message
 * 都不得改变结果分类。取值与 `login.autoenable.revoke*` 文案一一对应；
 * `marker_siblings_unsafe` 对应「写前拒绝、零回收」的裸错误格。
 */
export type LoginRevokeReason =
  | 'revoked'
  | 'unowned'
  | 'profile_kept'
  | 'inherited'
  | 'ownership_lost'
  | 'state_unconfirmed'
  | 'profile_failed'
  | 'marker_failed'
  | 'failed'
  | 'marker_siblings_unsafe';

/** 撤销自动启用的结果（登出面呈现用；本切片只交付模块与测试）。 */
export interface LoginRevokeOutcome {
  /** 语义结果（闭合判别）：**分支判据只读它**。 */
  reason: LoginRevokeReason;
  profileRemoved: boolean;
  markerRemoved: boolean;
  /** 本地化文案：只供呈现/诊断，**不得**用作流程判据。 */
  message: string;
  tone: 'success' | 'neutral' | 'error';
}

/**
 * LoginBridge 成功路径消费的窄面（真实实现是 {@link LoginProfileEnabler}；
 * 测试可注入假体）。桥只在**自己** `begin()` resolve 的 `authorized` 分支、
 * 且行是 pi-ai flow 行时调用——门槛①「authorized 来自本次发起」的结构保证。
 */
export interface LoginAutoEnable {
  run(input: LoginAutoEnableInput): Promise<LoginAutoEnableOutcome>;
  /**
   * 合同：「已登录但未启用」行的只启用补写（零 seam begin、零
   * prompt，只写最小 profile `{}` + 归属标记）。可选：缺席时桥不提供该恢复
   * 入口（降级组合照旧走 begin 路径，绝不猜）。
   */
  enableOnly?(catalogId: string): Promise<LoginAutoEnableOutcome>;
}

export interface LoginProfileDeps {
  settings?: LoginProfileSettingsSeam;
  logger: Logger;
}

/**
 * 冲突重放前复检不过的哨兵（update 与 unset 两路共用；区分
 * reason）：`rejected` = 证据读到但已失效（profile 已出现 / 归属丢失 / 内容
 * 改写）；`unreadable` = 证据本身读不到（describe 抛错/ns 不可得）——两者都
 * 零提交，呈现由调用方按可确证事实分派。
 */
class LoginGuardRecheckError extends Error {
  constructor(readonly reason: 'rejected' | 'unreadable') {
    super(`guard recheck ${reason}`);
  }
}

/**
 * 冲突重放前复检的（三态； update 与 unset 两路共用）：
 * 只有 `pass` 允许重放，且重放的 `expectedRevision` 必须取自本轮取证自身
 * （证据与 revision 同一次 describe），不得再读一次。`unreadable` = 取证
 * 读失败/ns 不可得——绝不当成「已缺席」放行（同判据：读不到 ≠ 没有）。
 */
type GuardRecheckVerdict =
  | { state: 'pass'; revision: number | undefined }
  | { state: 'rejected' }
  | { state: 'unreadable' };

/** SETTINGS_CONFLICT 的 duck 判定（宿主 SettingsConflictError.code；本模块
 * 只做分类不做信任边界，duck 足够且免去对 optional peer 的运行时 import）。 */
function isSettingsConflict(error: unknown): boolean {
  return (error as { code?: unknown } | null | undefined)?.code === 'SETTINGS_CONFLICT';
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

class MarkerSiblingError extends Error {
  constructor(keys: string[]) {
    super(t('login.autoenable.marker_blocked', { keys: keys.join(', ') }));
  }
}

/** Host volatile projection only declares login.autoProfiles. Refuse writes
 * that would strip other raw user keys, including on conflict replay. */
function assertMarkerSiblingsSafe(descriptor: { user?: unknown }): void {
  const login = asRecord(asRecord(descriptor.user)?.login);
  const keys = Object.keys(login ?? {}).filter((key) => key !== 'autoProfiles');
  if (keys.length > 0) throw new MarkerSiblingError(keys);
}

export class LoginProfileEnabler {
  constructor(private readonly deps: LoginProfileDeps) {}

  /**
   * 三门槛裁决 + 两笔写入 + 四格矩阵文案。绝不抛错（失败归入对应矩阵格，
   * 如实报错不静默）；门槛未过时零写入、文案维持「该凭据已写入」——
   * 不声称启用。
   */
  async run(input: LoginAutoEnableInput): Promise<LoginAutoEnableOutcome> {
    const settings = this.deps.settings;
    // 门槛①由调用方结构保证（只从桥自己的 authorized 分支进入）；这里按
    // flowKey 前缀防御一次：非 pi-ai flow key 一律零写入。
    if (!input.flowKey.startsWith(`${PI_AI_NS}/`) || input.flowKey !== `${PI_AI_NS}/${input.catalogId}`) {
      return { enabled: false, message: t('login.settled.authorized'), tone: 'success' };
    }
    if (settings === undefined) {
      this.deps.logger.warn('[dsh-build-tui] login auto-enable skipped: settings service unavailable');
      return { enabled: false, message: t('login.settled.authorized'), tone: 'success' };
    }
    // 门槛②（前半）：authorized 后现读必须 configured；读不到 → ①失败格
    // （authorized 却未能确认 record——宿主异常，如实报，不写任何东西）。
    if (input.nowConfigured !== true) {
      this.deps.logger.warn(
        `[dsh-build-tui] login auto-enable skipped: record ${input.flowKey} not confirmed after authorized`,
      );
      return {
        enabled: false,
        message: t('login.autoenable.record_unconfirmed'),
        tone: 'error',
      };
    }
    // 门槛②：只有「此前不存在」才自动启用——begin() 前的基线读是唯一安全
    // 证据。收窄原因：宿主 `credentials/record-updated` 对同值
    // modifyRecord 也发出，事件不能当「值不同」的实证；「值是否不同」无法
    // 安全验证——比较就得把密钥读进插件内存（secret 单通道）。基线读失败
    // （undefined）→ fail-closed 零自动写、如实呈现；原样已在（true）→ 不写。
    if (input.baselineConfigured !== false) {
      if (input.baselineConfigured === undefined) {
        this.deps.logger.warn(
          `[dsh-build-tui] login auto-enable skipped: baseline read failed for ${input.flowKey}; failing closed`,
        );
        return {
          enabled: false,
          message: t('login.autoenable.baseline_unknown'),
          tone: 'neutral',
        };
      }
      return { enabled: false, message: t('login.settled.authorized'), tone: 'success' };
    }
    // 门槛③：写前重读 profile 仍不存在该 provider 键（生效值现读，非旧快照）。
    // 首笔写入的 revision 与这份取证**同一轮**（同一次
    // describe 拿齐「仍不存在」与 revision）；冲突重放走 {@link writeGuardedOnce}
    // 的三态复检——取证读失败绝不当「profile 不存在」放行（同判据
    // 扩展到 update 路径）。
    const piAi = this.describeNs(settings, PI_AI_NS);
    if (piAi === undefined) {
      // llm-pi-ai 条目不可配置（适配器未挂载/无 volatile 字段）→ ②必然失败。
      this.deps.logger.warn('[dsh-build-tui] login auto-enable failed: llm-pi-ai entry is not configurable');
      return { enabled: false, message: t('login.autoenable.profile_failed'), tone: 'neutral' };
    }
    const providers = asRecord(asRecord(piAi.value)?.providers);
    if (providers !== undefined && providers[input.catalogId] !== undefined) {
      // profile 已存在（用户的）→ 零写入；成功文案维持「该凭据已写入」。
      return { enabled: false, message: t('login.settled.authorized'), tone: 'success' };
    }
    // 写入②：最小 profile——只加 `{}` 这一个键（深合并下 `{}` 对任何已有
    // 值是零键 no-op，冲突重放也不会改写用户字段）。重放前的门槛③复检与
    // 重放 revision 出自同一轮 describe（profileRecheck，三态）。
    try {
      await this.writeGuardedOnce(
        (expectedRevision) => settings.update(PI_AI_NS, { providers: { [input.catalogId]: {} } }, expectedRevision),
        piAi.revision,
        'profile',
        () => this.profileRecheck(settings, input.catalogId),
      );
    } catch (error) {
      if (error instanceof LoginGuardRecheckError) {
        if (error.reason === 'rejected') {
          // 冲突窗口里 profile 被并行写者（用户）创建：它不是我们写的，绝不
          // 落标记（否则 /logout 会把用户手写 profile 当我们的回收）。
          this.deps.logger.info(
            `[dsh-build-tui] login auto-enable skipped: profile ${input.catalogId} appeared during the conflict window`,
          );
          return { enabled: false, message: t('login.settled.authorized'), tone: 'success' };
        }
        // unreadable：重放取证读不到 → 零 profile 提交、零 marker（不得
        // 静默认领用户的 profile；按可确证事实呈现——①成②败格）。
        this.deps.logger.warn(
          `[dsh-build-tui] login auto-enable: replay evidence unreadable for ${input.catalogId}; zero commit`,
        );
        return { enabled: false, message: t('login.autoenable.profile_failed'), tone: 'neutral' };
      }
      this.deps.logger.warn(
        `[dsh-build-tui] login auto-enable: profile write failed for ${input.catalogId}: ${errorMessage(error)}`,
      );
      // ①成②败：不写标记（不落假账）；不回滚（①是宿主写的，本来就没动）。
      return { enabled: false, message: t('login.autoenable.profile_failed'), tone: 'neutral' };
    }
    // 写入③：归属标记，与 profile 那一笔绑定（②零提交绝不落笔）；失败不
    // 回滚②（TUI 不持回滚政策），后果如实告知。
    try {
      await this.writeMarker(settings, input.catalogId);
    } catch (error) {
      this.deps.logger.warn(
        `[dsh-build-tui] login auto-enable: marker write failed for ${input.catalogId}: ${errorMessage(error)}`,
      );
      return { enabled: true, message: error instanceof MarkerSiblingError ? error.message : t('login.autoenable.marker_failed'), tone: 'neutral' };
    }
    this.deps.logger.info(`[dsh-build-tui] login auto-enabled route: ${input.catalogId}`);
    return { enabled: true, message: t('login.autoenable.all_ok'), tone: 'success' };
  }

  /**
   * 「已登录但未启用」行的只启用补写（合同）：record 已在、该
   * provider 的 profile 缺——用户从登录列表选中该行时**只**补写最小 profile
   * `{}` + 归属标记，不发起任何 seam `begin`、不发 prompt。门槛②不适用
   * （这不是「登录成功的自动附随」，是用户对该行的显式选择）；门槛③与
   * 的三态取证**完整**适用：一轮 describe 拿齐「profile 仍不存在」与首笔
   * revision，冲突重放前经 {@link profileRecheck} 重新取证——读不到 → 零
   * 提交零 marker，profile 出现（用户在窗口里自己补了）→ 零提交不认领。
   * 调用方（LoginBridge）负责行资格与「选中时现读 record/profile」；本模块
   */
  async enableOnly(catalogId: string): Promise<LoginAutoEnableOutcome> {
    const settings = this.deps.settings;
    if (settings === undefined) {
      this.deps.logger.warn('[dsh-build-tui] login enable-only skipped: settings service unavailable');
      return { enabled: false, message: t('login.enableonly.failed'), tone: 'neutral' };
    }
    const piAi = this.describeNs(settings, PI_AI_NS);
    if (piAi === undefined) {
      // 门槛③取证读不到（describe 抛错/ns 不可得）→ 换成「不存在」就会覆盖
      // 用户可能正要手写的配置——fail-closed 零写入、如实呈现。
      this.deps.logger.warn('[dsh-build-tui] login enable-only: llm-pi-ai state unreadable; failing closed');
      return { enabled: false, message: t('login.enableonly.unconfirmed'), tone: 'neutral' };
    }
    const providers = asRecord(asRecord(piAi.value)?.providers);
    if (providers !== undefined && providers[catalogId] !== undefined) {
      // 选中后 profile 已存在（用户自己补了/状态已变）→ 零写入、如实呈现。
      return { enabled: false, message: t('login.enableonly.exists'), tone: 'neutral' };
    }
    try {
      await this.writeGuardedOnce(
        (expectedRevision) => settings.update(PI_AI_NS, { providers: { [catalogId]: {} } }, expectedRevision),
        piAi.revision,
        'profile',
        () => this.profileRecheck(settings, catalogId),
      );
    } catch (error) {
      if (error instanceof LoginGuardRecheckError) {
        // rejected = 用户在窗口里自己写了 profile → 不认领；unreadable = 取证
        // 读不到 → 零提交。两者都零 marker、按可确证事实呈现。
        this.deps.logger.warn(`[dsh-build-tui] login enable-only stopped for ${catalogId}: ${error.reason}`);
        return {
          enabled: false,
          message: error.reason === 'rejected' ? t('login.enableonly.exists') : t('login.enableonly.unconfirmed'),
          tone: 'neutral',
        };
      }
      this.deps.logger.warn(
        `[dsh-build-tui] login enable-only: profile write failed for ${catalogId}: ${errorMessage(error)}`,
      );
      return { enabled: false, message: t('login.enableonly.failed'), tone: 'neutral' };
    }
    // 归属标记：与 profile 那一笔绑定（profile 零提交绝不落笔）；失败不回滚
    // （TUI 不持回滚政策），后果如实告知。
    try {
      await this.writeMarker(settings, catalogId);
    } catch (error) {
      this.deps.logger.warn(
        `[dsh-build-tui] login enable-only: marker write failed for ${catalogId}: ${errorMessage(error)}`,
      );
      return { enabled: true, message: error instanceof MarkerSiblingError ? error.message : t('login.enableonly.marker_failed'), tone: 'neutral' };
    }
    this.deps.logger.info(`[dsh-build-tui] login enable-only: route ${catalogId} enabled`);
    return { enabled: true, message: t('login.enableonly.done'), tone: 'success' };
  }

  /**
   * 撤销自动启用（归属证明版；归属与内容绑同一份取证）。
   * 先证归属再动手：归属标记不在原始 user 层 → 不是我们自动启用的，零写入、
   * 只如实告知（绝不盲删 profile——unset 删的是整格，会连用户手写字段一起删）。
   * 标记在 → 按 profile 原始 user 段分派：严格 `{}`（与 /logout 三分支共用
   * {@link profileSectionStrictlyEmpty}）→ 整键可删；被改写 → 不动 profile、
   * 只清标记、如实呈现「已保留」。归属取证读**一次** describe（两个 ns 的
   * user 层与 revision 同源），写入各自绑定本 namespace 的 revision；冲突
   * 重放前**重新取证**（归属 + 内容都复检； marker、内容与
   * 重放 revision 出自同一轮可读的 describe，任一读失败/ns 不可得 → 零提交
   * 按「状态不可确认」呈现，绝不「读不出来先放行、再用后来读到的 revision
   * 重放」）。删除后重读生效值——继承层补位时 unset 是「写回
   * 继承值」，此时不得报 removed /「已移除」。
   */
  async revoke(catalogId: string): Promise<LoginRevokeOutcome> {
    const settings = this.deps.settings;
    if (settings === undefined) {
      this.deps.logger.warn('[dsh-build-tui] login auto-enable revoke skipped: settings service unavailable');
      return { reason: 'failed', profileRemoved: false, markerRemoved: false, message: t('login.autoenable.revoke_failed'), tone: 'error' };
    }
    // 归属取证（归属与内容绑**同一份取证**——两个 namespace 的原始
    // user 层与 revision 必须出自同一次 describe()，不得各读各的；后续写入
    // 各自绑定本 namespace 的 revision）。任一 ns 读不到 → 什么都证明不了
    // → fail-closed 零写入。
    let build: { value?: unknown; user?: unknown; revision?: number } | undefined;
    let piAi: typeof build;
    try {
      const snapshot = settings.describe();
      build = snapshot.find((descriptor) => descriptor.ns === DSH_BUILD_NS);
      piAi = snapshot.find((descriptor) => descriptor.ns === PI_AI_NS);
    } catch (error) {
      this.deps.logger.warn(`[dsh-build-tui] login settings describe failed: ${errorMessage(error)}`);
    }
    if (build === undefined || piAi === undefined) {
      this.deps.logger.warn(
        `[dsh-build-tui] login auto-enable revoke skipped: settings state unreadable for ${catalogId}`,
      );
      return { reason: 'failed', profileRemoved: false, markerRemoved: false, message: t('login.autoenable.revoke_failed'), tone: 'error' };
    }
    const markerOurs = markerInUserLayer(asRecord(asRecord(build.user)?.login), catalogId);
    if (!markerOurs) {
      // 没有我们写的标记 → profile 是用户手写（或归属不明）→ 不删、不清、
      // 不猜，只如实告知（marker 是「这格是我们写的」唯一可证凭据）。
      this.deps.logger.info(
        `[dsh-build-tui] login auto-enable revoke skipped: no ownership marker for ${catalogId}`,
      );
      return {
        reason: 'unowned',
        profileRemoved: false,
        markerRemoved: false,
        message: t('login.autoenable.revoke_unowned'),
        tone: 'neutral',
      };
    }
    const profileSection = asRecord(asRecord(piAi.user)?.providers)?.[catalogId];
    try {
      assertMarkerSiblingsSafe(build);
    } catch (error) {
      this.deps.logger.warn(errorMessage(error));
      return { reason: 'marker_siblings_unsafe', profileRemoved: false, markerRemoved: false, message: errorMessage(error), tone: 'neutral' };
    }
    const profileBare = profileSection === undefined || profileSectionStrictlyEmpty(profileSection);
    let profileKept = false;
    let profileThrew = false;
    let markerThrew = false;
    let ownershipLost = false;
    let profileGuardUnreadable = false;
    let markerGuardUnreadable = false;
    if (!profileBare) {
      // 用户改写过：绝不动 profile，只清下面的标记，并如实呈现「已保留」。
      profileKept = true;
    } else if (profileSection !== undefined) {
      // unset（含冲突重放）的前置是「归属标记仍属于本工具**且**
      // profile 原始 user 段仍严格 {}」——重放前两者都重跑，任一失效即零
      // 提交。只复检内容会让「唯一归属凭据已失效」的空 profile 继续被回收
      // （probe markerLostDuringProfileConflict）。
      // （profileRewriteConflictContentReadFails）：重放取证**一轮
      // 拿齐**——marker（dsh-build user 层）、内容（llm-pi-ai user 层）与
      // 重放要用的 revision 出自同一次 describe()；describe 抛错或任一 ns
      // 不可得 → unreadable 零提交。读失败绝不当「section 缺席」放行、
      // 绝不借后来恢复的读取重放（修复前该路径会删掉用户非空 profile）。
      let ownershipLostInWindow = false;
      try {
        await this.unsetGuardedOnce(
          settings,
          PI_AI_NS,
          ['providers', catalogId],
          piAi.revision,
          () => {
            let snapshot: ReturnType<LoginProfileSettingsSeam['describe']>;
            try {
              snapshot = settings.describe();
            } catch (error) {
              this.deps.logger.warn(
                `[dsh-build-tui] login auto-enable revoke: replay evidence unreadable for ${catalogId}: ${errorMessage(error)}`,
              );
              return { state: 'unreadable' };
            }
            const buildNow = snapshot.find((descriptor) => descriptor.ns === DSH_BUILD_NS);
            const piAiNow = snapshot.find((descriptor) => descriptor.ns === PI_AI_NS);
            if (buildNow === undefined || piAiNow === undefined) {
              // 任一 ns 不可得 = 取证不完整 → 同样零提交（不得借「缺席」放行）。
              return { state: 'unreadable' };
            }
            assertMarkerSiblingsSafe(buildNow);
            if (!markerInUserLayer(asRecord(asRecord(buildNow.user)?.login), catalogId)) {
              ownershipLostInWindow = true;
              return { state: 'rejected' };
            }
            const sectionNow = asRecord(asRecord(piAiNow.user)?.providers)?.[catalogId];
            if (sectionNow === undefined || !profileSectionStrictlyEmpty(sectionNow)) {
              // 内容被改写/已消失 → 不再是「我们写的原样 {}」→ 零提交。
              return { state: 'rejected' };
            }
            return { state: 'pass', revision: piAiNow.revision };
          },
        );
      } catch (error) {
        if (error instanceof LoginGuardRecheckError) {
          if (error.reason === 'unreadable') {
            // 读失败 ≠ section 缺席：profile 那一笔零提交，按「状态不可确认」
            // 如实呈现。
            profileGuardUnreadable = true;
          } else if (ownershipLostInWindow) {
            // 归属在窗口里失效 → profile 那一笔零提交。
            ownershipLost = true;
          } else {
            // 冲突窗口里 profile 被改写：内容复检不过 → 零写入、按保留呈现。
            profileKept = true;
          }
        } else {
          profileThrew = true;
          this.deps.logger.warn(
            `[dsh-build-tui] login auto-enable revoke: profile unset failed for ${catalogId}: ${errorMessage(error)}`,
          );
        }
      }
    }
    // 标记是我们写的，一律清（guard：重放前标记仍须在 user 层为 true）。
    // 重放取证与 revision 同一轮（三态）——读失败零提交、按「状态
    // 不可确认」呈现，不得当成「标记已不在」。
    // The initial snapshot and each replay must be safe for host volatile
    // projection. Do not silently discard custom login.* siblings.
    try {
      await this.unsetGuardedOnce(
        settings,
        DSH_BUILD_NS,
        ['login', 'autoProfiles', catalogId],
        build.revision,
        () => {
          let snapshot: ReturnType<LoginProfileSettingsSeam['describe']>;
          try {
            snapshot = settings.describe();
          } catch (error) {
            this.deps.logger.warn(
              `[dsh-build-tui] login auto-enable revoke: marker replay evidence unreadable for ${catalogId}: ${errorMessage(error)}`,
            );
            return { state: 'unreadable' };
          }
          const buildNow = snapshot.find((descriptor) => descriptor.ns === DSH_BUILD_NS);
          if (buildNow === undefined) return { state: 'unreadable' };
          assertMarkerSiblingsSafe(buildNow);
          if (!markerInUserLayer(asRecord(asRecord(buildNow.user)?.login), catalogId)) {
            return { state: 'rejected' };
          }
          return { state: 'pass', revision: buildNow.revision };
        },
      );
    } catch (error) {
      if (error instanceof LoginGuardRecheckError) {
        if (error.reason === 'unreadable') {
          markerGuardUnreadable = true;
        }
        // rejected = 标记已不在（窗口里被别人清了）→ 按事后状态如实报。
      } else {
        markerThrew = true;
        this.deps.logger.warn(
          `[dsh-build-tui] login auto-enable revoke: marker unset failed for ${catalogId}: ${errorMessage(error)}`,
        );
      }
    }
    // 事后重读生效值。unset 在继承层有值时写回继承值，「调用成功」≠
    // 「已移除」；读失败同样按仍在算（不把读不到说成已删干净）。
    const profileEffective = this.profileEffective(settings, catalogId);
    const markerEffective = this.markerEffective(settings, catalogId);
    // removed 按「事后生效值不在」的状态判，不按「op 是否成功」的动作判。
    const profileRemoved = !profileKept && !profileThrew && !profileEffective;
    const markerRemoved = !markerThrew && !markerEffective;
    if (profileThrew && markerThrew) {
      return { reason: 'failed', profileRemoved: false, markerRemoved: false, message: t('login.autoenable.revoke_failed'), tone: 'error' };
    }
    if (profileThrew) {
      return {
        reason: 'profile_failed',
        profileRemoved: false,
        markerRemoved,
        message: t('login.autoenable.revoke_profile_failed'),
        tone: 'neutral',
      };
    }
    if (markerThrew) {
      return {
        reason: 'marker_failed',
        profileRemoved,
        markerRemoved: false,
        message: t('login.autoenable.revoke_marker_failed'),
        tone: 'neutral',
      };
    }
    if (profileGuardUnreadable || markerGuardUnreadable) {
      // 重放取证读失败 → 对应那一笔零提交。profileRemoved=false
      //（读不到按未移除算），绝不满报 removed/成功；按「状态不可确认」呈现。
      return {
        reason: 'state_unconfirmed',
        profileRemoved: false,
        markerRemoved,
        message: t('login.autoenable.revoke_state_unconfirmed'),
        tone: 'neutral',
      };
    }
    if (ownershipLost) {
      // 归属在窗口里失效 → profile 那一笔零提交（marker 那一笔按自己
      // 的 guard 走，其事后状态如实反映在 markerRemoved），按实际结果呈现——
      // 绝不报 removed_reclaimed/success。
      return {
        reason: 'ownership_lost',
        profileRemoved: false,
        markerRemoved,
        message: t('login.autoenable.revoke_ownership_lost'),
        tone: 'neutral',
      };
    }
    if (markerEffective) {
      // 标记被继承/组合层重断言（unset 写回继承值）：本层清了也删不净，
      // 不得报完全成功。
      return {
        reason: 'inherited',
        profileRemoved,
        markerRemoved: false,
        message: t('login.autoenable.revoke_inherited'),
        tone: 'neutral',
      };
    }
    if (profileKept) {
      return {
        reason: 'profile_kept',
        profileRemoved: false,
        markerRemoved,
        message: t('login.autoenable.revoke_profile_kept'),
        tone: 'neutral',
      };
    }
    if (!profileEffective) {
      return { reason: 'revoked', profileRemoved: true, markerRemoved, message: t('login.autoenable.revoked'), tone: 'success' };
    }
    // 本层 unset 落笔但生效值仍在（继承层补位写回）：如实报「未真正移除」。
    return { reason: 'inherited', profileRemoved: false, markerRemoved, message: t('login.autoenable.revoke_inherited'), tone: 'neutral' };
  }


  /**
   * 冲突重放恰好一次的共用写入原语（update 与 unset 两路共用**一套**
   * 三态取证，不写第二套）：首笔绑定调用方本轮取证的 `expectedRevision`；
   * SETTINGS_CONFLICT → 重跑 `recheck()` 三态复检——`pass` 才用**本轮取证
   * 自带的 revision** 重放；`rejected`/`unreadable` 抛
   * {@link LoginGuardRecheckError}，一个字节都不写。绝不「读不出来先放行、
   * 再借后来读到的 revision 重放」，也绝不把读失败当「已缺席」
   * （读不到 ≠ 没有）。
   */
  private async writeGuardedOnce(
    attempt: (expectedRevision: number | undefined) => Promise<void>,
    expectedRevision: number | undefined,
    label: string,
    recheck: () => GuardRecheckVerdict,
  ): Promise<void> {
    try {
      await attempt(expectedRevision);
      return;
    } catch (error) {
      if (!isSettingsConflict(error)) throw error;
      this.deps.logger.warn(
        `[dsh-build-tui] login ${label} write hit SETTINGS_CONFLICT; re-checking evidence before replay`,
      );
    }
    const verdict = recheck();
    if (verdict.state === 'unreadable') throw new LoginGuardRecheckError('unreadable');
    if (verdict.state === 'rejected') throw new LoginGuardRecheckError('rejected');
    await attempt(verdict.revision);
  }

  /**
   * unset 路径写入（mutate）：`expectedRevision` 与归属取证同一快照；
   * SETTINGS_CONFLICT 重放前**重跑 `recheck`**（三态：取证与重放
   * revision 同一轮）——`rejected`（证据已失效）或 `unreadable`（证据读不到）
   * 都抛 {@link LoginGuardRecheckError} 零写入。
   */
  private async unsetGuardedOnce(
    settings: LoginProfileSettingsSeam,
    ns: string,
    path: readonly string[],
    expectedRevision: number | undefined,
    recheck: () => GuardRecheckVerdict,
  ): Promise<void> {
    const ops = [{ op: 'unset', path }] as const;
    await this.writeGuardedOnce(
      (revision) => settings.mutate(ns, ops, revision),
      expectedRevision,
      `unset on ${ns} at ${path.join('.')}`,
      recheck,
    );
  }

  /**
   * 门槛③的写前/重放前复检（三态取证）：一轮 describe 拿齐「profile 仍
   * 不存在」与写入/重放 revision——describe 抛错或 ns 不可得 → `unreadable`
   * （绝不当「不存在」放行）；profile 已出现 → `rejected`（零提交，不认领
   * 用户的 profile）；否则 `pass` + 本轮 revision。
   */
  private profileRecheck(settings: LoginProfileSettingsSeam, catalogId: string): GuardRecheckVerdict {
    let descriptor: ReturnType<LoginProfileSettingsSeam['describe']>[number] | undefined;
    try {
      descriptor = settings.describe().find((entry) => entry.ns === PI_AI_NS);
    } catch (error) {
      this.deps.logger.warn(
        `[dsh-build-tui] login auto-enable: profile evidence unreadable for ${catalogId}: ${errorMessage(error)}`,
      );
      return { state: 'unreadable' };
    }
    if (descriptor === undefined) return { state: 'unreadable' };
    const providers = asRecord(asRecord(descriptor.value)?.providers);
    if (providers !== undefined && providers[catalogId] !== undefined) return { state: 'rejected' };
    return { state: 'pass', revision: descriptor.revision };
  }

  /** 事后重读：生效值里该 provider 的 profile 是否仍在（读失败按仍在算）。 */
  private profileEffective(settings: LoginProfileSettingsSeam, catalogId: string): boolean {
    const descriptor = this.describeNs(settings, PI_AI_NS);
    if (descriptor === undefined) return true;
    const providers = asRecord(asRecord(descriptor.value)?.providers);
    return providers?.[catalogId] !== undefined;
  }

  /** 事后重读：生效值里归属标记是否仍为 true（读失败按仍在算）。 */
  private markerEffective(settings: LoginProfileSettingsSeam, catalogId: string): boolean {
    const descriptor = this.describeNs(settings, DSH_BUILD_NS);
    if (descriptor === undefined) return true;
    return markerInUserLayer(asRecord(asRecord(descriptor.value)?.login), catalogId);
  }

  private describeNs(settings: LoginProfileSettingsSeam, ns: string): {
    value?: unknown;
    user?: unknown;
    revision?: number;
  } | undefined {
    try {
      return settings.describe().find((descriptor) => descriptor.ns === ns);
    } catch (error) {
      this.deps.logger.warn(
        `[dsh-build-tui] login settings describe failed for ${ns}: ${errorMessage(error)}`,
      );
      return undefined;
    }
  }

  private async writeMarker(settings: LoginProfileSettingsSeam, catalogId: string): Promise<void> {
    const snapshot = () => {
      const descriptor = this.describeNs(settings, DSH_BUILD_NS);
      if (descriptor === undefined) throw new LoginGuardRecheckError('unreadable');
      assertMarkerSiblingsSafe(descriptor);
      return descriptor;
    };
    const initial = snapshot();
    await this.writeGuardedOnce(
      (revision) => settings.update(DSH_BUILD_NS, { login: { autoProfiles: { [catalogId]: true } } }, revision),
      initial.revision,
      'marker',
      () => ({ state: 'pass', revision: snapshot().revision }),
    );
  }
}

/**
 * 归属标记的读法（唯一判据）：**原始 user 层**的
 * `login.autoProfiles.<id>` 严格 `=== true`。只认 user 层——我们只写过
 * user 层；继承/组合层的标记不是本工具写的，不能当归属凭据（也绝不为它
 * 发 unset——那会把继承值写回 user 层）。 起导出：/logout 三分支的
 * 归属路由复用本判据（spec 明文「不得写第二套」）。
 */
export function markerInUserLayer(login: Record<string, unknown> | undefined, catalogId: string): boolean {
  return asRecord(login?.autoProfiles)?.[catalogId] === true;
}

/**
 * 「profile 仍是自动启用写入的原样」的唯一判据：**严格深等于 `{}`**（无自
 * 有键的普通对象；非对象一律 false）。/logout 三分支（后继切片）必须复用
 * 本函数，不得另写第二套比较——两处判据分叉等于归属判定分叉。
 */
export function profileSectionStrictlyEmpty(value: unknown): boolean {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return false;
  return Object.keys(value as Record<string, unknown>).length === 0;
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}
