/**
 * 一次登录尝试的管道（LoginBridge）。
 *
 * 职责：把宿主 authorization seam 的一次
 * `begin()` 尝试折成 `login_attempt` 全量快照帧（notify → `waiting_browser`、
 * prompt → `prompting`、结算 → `closed` + 一行 `command_result`），并守住
 * 四条硬不变量：
 *
 * **secret 单通道**：明文只经 `login-answer` 动作上行一次，
 *   `answer()` 把它 resolve 进 flow 的 prompt resolver 后立即清引用；帧、
 *   `command_result`、日志、错误文案一律不得出现明文或其后缀片段。
 *   把这条从「我们不主动回显」升级为**输出面
 *   保证**：`answer()` 把明文及其全部 ≥4 字后缀登记进本次尝试的脱敏集合，
 *   桥离开的**每一个字符串**（帧字段、`command_result`、logger 最终串，
 *   无论来自我们、宿主还是 flow）都过 `redact` 换成固定标记。集合只在
 *   本次尝试有效：结算终态 / `dispose()` 清空，不跨尝试、不持久、不进日志。
 *   已知例外见 `onPrompt`（select 的 `options[].id` 是回传合同值）。
 * **取消语义**：`prompting` 的取消 = 拒答
 *   （`AuthorizationDeclinedError` —— 宿主把「人说不要」折成 `cancelled`，
 *   文案中性）；`waiting_browser`/`completing` 的取消 = seam `cancel(key)`。
 *   结算 `cancelled` 时重读该凭据键：记录出现了 → 「已取消，但该凭据仍被
 *   写入了；可用 /logout 删除」，绝不声称「已取消，未写入」。
 * **迟到写入不归因**：`credentials/record-updated` 只带 key
 *   无尝试身份 —— 结算后同 key 又变化 → 「该凭据在本次尝试之后又发生了
 *   变化」；record 被删 → 「该凭据已被删除」。外部编辑与已取消 flow 的
 *   迟到写入呈现一致。finalize 窗口（结算呈现进行中）到达的变化也不再
 *   丢弃：置旗标留痕，结算呈现后重读补一条同样的事实。
 *   此事件**不再**作门槛②「值不同」的证据（宿主对同值
 *   `modifyRecord` 也发事件）——它只服务呈现。
 * **revision 单调**：每推一帧自增；构造时从会话指针
 *   （`CommandBridge.loginRevision`）续起，推送经注入的 `pushControl` 写回
 *   该指针 —— 判据语义不变：只认推送过的帧。
 *
 * 每次尝试现场构造一个实例；同一实例至多
 * 结算一次（幂等），被新尝试交接（`mute`/`dispose`）后保持静默 —— 同一
 * key 不出现两次结算。在飞重入（seam 报 `inFlight`）
 * 走 `cancel(key)` → 等一次 `authorization/settled`（有限超时）→ 再 begin；
 * settled 迟迟不到只报一行 warning，不做等待循环。
 *
 * reference 行进 **key 臂**：secret prompt 拿明文
 * → **只** `credentials.set(ref, value)`——不写 pi-ai record、不写 profile、
 * 不落归属标记；引用名写入前现读（`src/login.ts` 的共享读取），env 来源/
 * 只读源不发题、如实回报。仍不做：登出与 `startSignIn` 账号臂——
 * completing 相只留承载方法（`pushCompleting`，账号臂接入时复用）。 已
 * 接线：authorized 分支对 pi-ai flow 行调用 `src/login-profile.ts` 的自动
 * 启用（三门槛 + 三笔写入四格矩阵），账号臂零 TUI 写入、不进该模块；key
 * 臂同样不进（只有引用那一笔，无 profile 无标记）。
 */
import { AuthorizationDeclinedError } from '@deepseek-ai/dsh-authorization';
// 仅类型副作用：加载 dsh-credentials 的 cordis Events 增补
// （`credentials/record-updated`），让接线层 `ctx.on` 获得事件名类型。
import type {} from '@deepseek-ai/dsh-credentials';
import type { Logger } from '@deepseek-ai/cordis';
import { RESYNC_CONTROL_SEQ } from './types.js';
import type { JsonValue, LoginAttemptPayload, PresentationEvent } from './types.js';
import { t } from './i18n.js';
import { DEEPSEEK_OFFICIAL_NS, PI_AI_NS, loginRowFlowKey, readOfficialKeyRef, readPiAiProfiles, readPiAiProfilesChecked } from './login.js';
import type { LoginAuthorizationSeam, LoginRow, LoginSettingsSeam } from './login.js';
import type { LoginAutoEnable, LoginAutoEnableOutcome } from './login-profile.js';


/** seam notice（AuthorizationNotice 子集；绝不携带 secret）。 */
export interface LoginNotice {
  message: string;
  url?: string;
  code?: string;
}

/** seam prompt（AuthorizationPrompt 子集；signal 是 flow 撤题信号）。 */
export type LoginPromptRequest = { signal?: AbortSignal } & (
  | { kind: 'text'; message: string; placeholder?: string }
  | { kind: 'secret'; message: string; placeholder?: string }
  | {
      kind: 'select';
      message: string;
      options: readonly { id: string; label: string; description?: string }[];
    });

/** seam interaction（AuthorizationInteraction 子集）。 */
export interface LoginInteraction {
  notify(notice: LoginNotice): void;
  prompt(prompt: LoginPromptRequest): Promise<string>;
}

/** `AuthorizationRequest` 的 duck 型。 */
export interface LoginBeginRequest {
  key: string;
  method?: string;
  interaction: LoginInteraction;
  signal?: AbortSignal;
}

/** `ctx.authorization` 的尝试面（只读面 + begin/cancel）。 */
export interface LoginBeginAuthorizationSeam extends LoginAuthorizationSeam {
  begin(request: LoginBeginRequest): Promise<{ status: 'authorized' | 'cancelled' }>;
  cancel(key: string): void;
}

/**
 * `ctx.credentials` 的 record 在场面（迟到写入判定只需 configured 位）。
 * key 臂复用同一注入面：`describe`（引用状态，绝不暴露值）与
 * `set`（唯一的写入动作——只写引用）可选，缺席 = key 臂不可用（降级组合
 * 维持 `unsupported`，不谎称可登）。
 */
export interface LoginCredentialsRecordSeam {
  describeRecord(key: string): Promise<{ configured: boolean }>;
  describe?(ref: string): Promise<{ configured: boolean; source?: string; writable: boolean }>;
  set?(ref: string, value: string): Promise<void>;
}

/**
 * 依赖注入（spec：构造参数）。`pushControl` 由接线层组装：先经
 * `CommandBridge.advanceLoginRevision` 写回会话 revision 指针，再走
 * `pushControlNew` 出 native。`onSettled`/`onRecordUpdated` 是两个只带
 * key、无尝试身份的宿主事件订阅面。
 */
export interface LoginBridgeDeps {
  pushControl(event: PresentationEvent): void;
  pushResult(text: string, outcome?: 'success' | 'error' | 'warning'): void;
  resolveRow(rowId: string): LoginRow | undefined;
  authorization?: LoginBeginAuthorizationSeam;
  credentials?: LoginCredentialsRecordSeam;
  /**
   * key 臂现读引用名用（`src/login.ts` 的共享读取：pi-ai profile
   * 走 `readPiAiProfiles`、官方行走 `readNamespaceApiKeyRef`）。缺席时
   * reference 行解析不出引用名 → 如实中性结算（unresolved），绝不猜名。
   */
  settings?: LoginSettingsSeam;
  logger: Logger;
  /** `authorization/settled(key, settlement)` 订阅（在飞重入的一次性等待）。 */
  onSettled(listener: (key: string, settlement: string) => void): () => void;
  /** `credentials/record-updated(key)` 订阅（迟到写入呈现）。 */
  onRecordUpdated(listener: (key: string) => void): () => void;
  /** 在飞重入 settled 等待的有限超时（缺省 10s；测试注入小值）。 */
  settledWaitMs?: number;
  /**
   * 登录成功自动启用（pi-ai flow 臂专用；`src/login-profile.ts`）。
   * 只在**本桥自己** `begin()` resolve 的 `authorized` 分支、且行是
   * `llm-pi-ai` flow 行时调用——门槛①「authorized 来自本次发起」由该结构
   * 保证；账号臂/其它 scope 的行不进本模块（零 TUI 写入）。接线层在
   * `ctx.settings` 在场时构造 `LoginProfileEnabler` 注入；缺席 → undefined
   * （自动启用降级不发生，成功文案维持「该凭据已写入」）。
   */
  autoEnable?: LoginAutoEnable;
}

/** 在飞重入的 settled 等待上限（有限；只报一行 warning，不做等待循环）。 */
const DEFAULT_SETTLED_WAIT_MS = 10_000;

/** 脱敏标记：登记片段在出站字符串里一律替换为它。 */
const REDACTION_MARKER = '•••';
/** 登记进脱敏集合的最小片段长度（完整值与所有 ≥ 此长度的后缀）。 */
const MIN_REDACTION_LENGTH = 4;

interface PendingPrompt {
  /** 该待答 prompt 的种类（答案是否按明文登记，见 `answer()`）。 */
  kind: LoginPromptRequest['kind'];
  resolve(value: string): void;
  reject(error: unknown): void;
}

export class LoginBridge {
  private revision: number;
  /** 本次尝试的 seam key；begin 未受理（unsupported）前为 null。 */
  private key: string | null = null;
  private launched = false;
  /** 已结算（或被交接判死）。实例级幂等：结算呈现至多一次。 */
  private done = false;
  /** finalize 进行中（cancelled 的重读窗口）；期间 record-updated 不呈现。 */
  private finalizing = false;
  /** 被新尝试交接：不再推任何帧/结果（残留结算保持静默）。 */
  private muted = false;
  private baselineConfigured: boolean | undefined;
  /** 本次尝试的行（自动启用按行身份路由：只有 pi-ai flow 行进 模块）。 */
  private row: LoginRow | null = null;
  /**
   * finalize 窗口（done 且 finalizing）内到达的本 key record 变化：
   * 必须留痕——结算呈现完毕后重读补报，不得既不记也不呈现。flush 时清零
   * （窗口内多事件合并为一次补报；之后的走结算后逐事件路径）。
   */
  private recordChangedDuringFinalize = false;
  private pendingPrompt: PendingPrompt | null = null;
  private controller: AbortController | null = null;
  private disposeRecordWatch: (() => void) | null = null;
  /**
   * 本次尝试的脱敏集合：`answer` 拿到的明文与其全部 ≥4 字后缀。
   * **必须**是真私有（`#`）字段——普通 `private` 会进 `JSON.stringify(桥)`，
   * 等于把明文留在可序列化状态（违反 login-secret 的「桥不保留明文」）。
   * 只在本次尝试有效：结算终态（`finalize` 收尾）/ `dispose()` 清空；
   * `mute()` 不清——被交接的桥仍可能为在飞残流写一行 warning，集合在，
   * 那行就是干净的。读侧只经 `redact()`，从不外泄模式本身。
   */
  #redactions: Set<string> = new Set();

  constructor(
    private readonly deps: LoginBridgeDeps,
    /** 会话 revision 指针续起点（`CommandBridge.loginRevision`）。 */
    startRevision: number,
  ) {
    this.revision = startRevision;
  }

  /** 当前 revision（写回判据镜像；只认推送过的帧）。 */
  get loginRevision(): number {
    return this.revision;
  }

  /** 本次尝试的 seam key（交接判据用；未受理为 null）。 */
  get attemptKey(): string | null {
    return this.key;
  }

  /** 是否已结算（被交接判据用）。 */
  get settled(): boolean {
    return this.done;
  }

  /**
   * 脱敏集合的规模（只读诊断面；只给计数，绝不暴露模式本身）。原型
   * getter 不进 `JSON.stringify(桥)`——明文仍只在 `#redactions` 里。
   */
  get redactionCount(): number {
    return this.#redactions.size;
  }

  /**
   * 发起一次登录尝试（同步受理）。 reference 行进 key 臂
   * （secret prompt → 只写引用，见 {@link launchReference}）；写面缺席
   * （降级组合）维持 `unsupported`。flow/account 行仍走 seam `begin()`。
   */
  begin(rowOrId: LoginRow | string): 'started' | 'unsupported' {
    if (this.launched || this.done) return 'unsupported';
    const row = typeof rowOrId === 'string' ? this.deps.resolveRow(rowOrId) : rowOrId;
    if (row === undefined) return 'unsupported';
    if (row.kind === 'reference') {
      if (this.deps.credentials?.set === undefined || this.deps.credentials?.describe === undefined) {
        return 'unsupported';
      }
    } else if (this.deps.authorization === undefined) {
      return 'unsupported';
    }
    this.key = loginRowFlowKey(row);
    this.launched = true;
    if (row.kind === 'reference') void this.launchReference(row);
    else void this.launch(row);
    return 'started';
  }

  /**
   * `login-answer` 的唯一明文消费点：值恰好使用一次（resolve 进 flow 的
   * prompt resolver），随即清引用 —— 桥不保留明文（secret 不变量）。
   * resolve 前先把值与其全部 ≥4 字后缀登记进本次尝试的脱敏集合——
   * flow 在 resolve 的续体里就可能把值反射进异常/notice/下一题，登记必须
   * 先行。只登记 `secret`/`text` 的答案（用户键入/粘贴的明文，如回调 URL
   * 里的 code）；`select` 的答案是 option id——回传合同值，见 `onPrompt`
   * 的已知例外，登记它会把后续文案里的普通词抹掉。
   */
  answer(value: string): void {
    const pending = this.pendingPrompt;
    if (pending === null || this.done) return;
    if (pending.kind !== 'select') this.#registerRedactions(value);
    this.pendingPrompt = null;
    pending.resolve(value);
  }

  /**
   * `login-cancel`：prompting 相 = 拒答（`AuthorizationDeclinedError`——
   * 宿主据此把整次尝试结算为 `cancelled`，是「人说不要」不是故障）；
   * 其余相（waiting_browser/completing）= seam `cancel(key)`。
   */
  cancel(): void {
    if (this.key === null || this.done) return;
    const pending = this.pendingPrompt;
    if (pending !== null) {
      this.pendingPrompt = null;
      pending.reject(new AuthorizationDeclinedError());
      return;
    }
    // key 臂（reference 行）没有 seam 尝试可取消：唯一的写入发生在 answer
    // 之后的同步窄窗里，这里不发 seam cancel（未注册 key 只会炸出 NO_FLOW）。
    if (this.row?.kind === 'reference') return;
    try {
      this.deps.authorization?.cancel(this.key);
    } catch (error) {
      this.deps.logger.warn(
        this.#redact(
          `[dsh-build-tui] login cancel failed: ${error instanceof Error ? error.message : String(error)}`,
        ),
      );
    }
  }

  /**
   * 账号臂相（宿主 `exchanging|committing` → `completing`）。本切片不调用
   * （startSignIn 账号臂是更后的切片）；管道先承载， 接入时复用。
   */
  pushCompleting(message: string): void {
    if (this.muted || this.done) return;
    this.pushFrame({ phase: 'completing', completing: { message: this.#redact(message), canCancel: true } });
  }

  /**
   * 异 key 交接：新尝试接管呈现权，本桥静音（在飞则继续在 seam 里跑完，
   * 其结算保持静默 —— 帧面无 key 维度，跨尝试交错会误导）。
   */
  mute(): void {
    this.muted = true;
  }

  /**
   * 同 key 交接：呈现权 + 迟到写入订阅一起移交（旧「本次尝试」参照已过期，
   * 该 key 的 record-updated 呈现权归新桥）。脱敏集合一并清空（不跨
   * 尝试、不持久）。
   */
  dispose(): void {
    this.muted = true;
    this.disposeRecordWatch?.();
    this.disposeRecordWatch = null;
    this.#clearRedactions();
  }


  /** 把值与其全部 ≥4 字后缀（含完整值）登记进本次尝试的脱敏集合。 */
  #registerRedactions(value: string): void {
    for (let start = 0; start + MIN_REDACTION_LENGTH <= value.length; start++) {
      this.#redactions.add(value.slice(start));
    }
  }

  #clearRedactions(): void {
    this.#redactions.clear();
  }

  /**
   * 出站字符串的最后一道闸：把集合里每个登记片段替换为固定标记。长模式
   * 优先（先完整值后后缀），短后缀不会在长模式替换后留下可辨残片；分段
   * 替换用 split/join（字面量语义）——模式来自用户输入，绝不过正则。
   */
  #redact(text: string): string {
    if (this.#redactions.size === 0 || text.length === 0) return text;
    let out = text;
    const patterns = [...this.#redactions].sort((a, b) => b.length - a.length);
    for (const pattern of patterns) out = out.split(pattern).join(REDACTION_MARKER);
    return out;
  }


  private async launch(row: LoginRow): Promise<void> {
    // （合同）：「已登录但未启用」行的 Enter 只补写 profile、不重新
    // 登录（零 seam begin、零 prompt）。资格在选中此刻现算（见
    // {@link tryEnableOnly}）；不确认的行形态一律照旧走既有 begin 路径。
    if (await this.tryEnableOnly(row)) return;
    const authorization = this.deps.authorization;
    if (authorization === undefined || this.key === null) return;
    // 真正跑 flow 前复验行资格（列表打开后配置可能被外部改写；
    // 与 reference 臂的写前现读对仗）。过期 → 不发 begin、不写任何东西，
    // 中性「列表已过期」结算——绝不写出无人读的孤儿 record。
    if (this.flowRowStale(row)) {
      this.row = row;
      this.finalizeStaleList();
      return;
    }
    this.row = row;
    // 在飞重入：残留尝试 cancel → 等一次 settled（有限超时）→
    // 再 begin。settled 迟迟不到只报一行 warning（quiesce 内），不做等待循环。
    if (this.seamInFlight(this.key)) {
      try {
        await this.quiesce(this.key);
      } catch (error) {
        this.deps.logger.warn(
          this.#redact(
            `[dsh-build-tui] login reentry quiesce failed: ${error instanceof Error ? error.message : String(error)}`,
          ),
        );
      }
    }
    if (this.muted || this.done) return;
    // 基线读（「记录出现了」的判定基准；读失败 → undefined → 取保守措辞）。
    this.baselineConfigured = await this.readConfigured();
    if (this.muted || this.done) return;
    // 所有必要的等待（在飞交接 settled、baseline 现读）走完
    // 之后、真正 `authorization.begin` 之前，用同一判据**再核一次**行资格
    // 入口复验之后还有异步窗口，窗口里配置可能又被外部改写（实测：
    // baseline / quiesce 两个窗口改绑后 flow 照跑并写出孤儿 record）。资格
    // 变了 → 不 begin、不写 record，中性「列表已过期」结算（与入口复验同
    // 构；flow 已启动之后的配置变更属更广宿主合同，不在本防线内）。
    if (this.flowRowStale(row)) {
      this.finalizeStaleList();
      return;
    }
    this.controller = new AbortController();
    this.disposeRecordWatch = this.deps.onRecordUpdated((key) => void this.onRecordUpdated(key));
    const interaction: LoginInteraction = {
      notify: (notice) => this.onNotify(notice),
      prompt: (prompt) => this.onPrompt(prompt),
    };
    const request: LoginBeginRequest = {
      key: this.key,
      ...(row.identity.method === undefined ? {} : { method: row.identity.method }),
      interaction,
      signal: this.controller.signal,
    };
    try {
      const outcome = await authorization.begin(request);
      await this.finalize(outcome.status);
    } catch (error) {
      if (error instanceof AuthorizationDeclinedError) {
        // 防御臂：正常路径 decline 由宿主折成 resolve cancelled，
        // 只有宿主语义漂移时才从这里走；同样按「人说不要」呈现。
        await this.finalize('cancelled');
      } else {
        const message = error instanceof Error ? error.message : String(error);
        this.deps.logger.warn(this.#redact(`[dsh-build-tui] login attempt failed: ${message}`));
        await this.finalize('failed', message);
      }
    }
  }

  /**
   * （合同）的「只启用」臂：列表里的 `configured-not-enabled` 行
   * （record 在、该 provider 的 profile 缺），Enter 的合同行为是补写最小
   * profile `{}` + 归属标记，**不重新登录**。行状态不认列表快照、不从
   * rowId 猜——就在选中此刻现读：
   * - record 经 `describeRecord` 现读 configured；profile 经
   *   {@link readPiAiProfilesChecked}（三态）现读；
   * - 只有「configured === true **且** profile 可证缺失」才进本臂；其余
   *   （未登录、读失败、settings/执行器缺席、非 pi-ai flow 行）一律返回
   *   false 照旧走 begin（不确定的状态不写 settings；begin 管道内部另有
   *   门槛②③ fail-closed）；
   * - profile 在选中后已存在 → 零写入、中性如实呈现，也不 begin（该行实际
   *   已是「已登录」）；
   * 补写经 {@link LoginAutoEnable.enableOnly}（门槛③ + 三态取证，
   *   marker 与 profile 绑定）。
   * 呈现与 key 臂同构：一帧 closed 结算 + 一行 command_result（无 record
   * 语义、无 prompt、零 seam begin）。
   */
  private async tryEnableOnly(row: LoginRow): Promise<boolean> {
    if (row.kind !== 'flow' || row.identity.source !== PI_AI_NS) return false;
    const enableOnly = this.deps.autoEnable?.enableOnly;
    if (this.deps.settings === undefined || this.deps.credentials === undefined || enableOnly === undefined) {
      return false;
    }
    const recordConfigured = await this.readConfigured();
    if (this.muted || this.done) return true;
    if (recordConfigured !== true) return false;
    const read = readPiAiProfilesChecked(this.deps.settings);
    if (!read.readable) return false;
    this.row = row;
    if (read.profiles.get(row.identity.refOrKey) !== undefined) {
      // 行实际已是「已登录」（列表快照过期）：零写入、如实呈现；不 begin。
      this.finalizeReference({ outcome: 'failed', message: t('login.enableonly.exists'), tone: 'neutral' });
      return true;
    }
    const outcome = await enableOnly(row.identity.refOrKey);
    if (this.muted) return true;
    this.finalizeReference({
      outcome: outcome.enabled ? 'authorized' : 'failed',
      message: outcome.message,
      tone: outcome.tone,
    });
    return true;
  }

  private seamInFlight(key: string): boolean {
    try {
      return this.deps.authorization?.list().some((entry) => entry.key === key && entry.inFlight === true) ?? false;
    } catch {
      return false;
    }
  }

  /**
   * flow 行的行资格现读（与 reference 臂的写前现读对仗）。
   * 只拦**可确证**的过期——「资格变了」，不是「读不到」（三态：
   * settings 读失败 / flow list 抛错时不拦，拦错一次就是把用户明确要的
   * 登录挡在门外）：
   * - profile 新带 `apiKeyEnv` → record 无人读（`apiKeyEnv` 遮蔽它），
   *   跑了就是写出孤儿 record；
   * - DeepSeek profile 被删 → 双轴规则本就该由账号行顶替，flow 行已不在
   *   列举语义里；
   * - flow key 已从 seam 撤registered（注册表非空可见时）→ begin 必败，
   *   早拒并说明；
   * 非 pi-ai 的 flow 行（账号行等）不进本判据。
   */
  private flowRowStale(row: LoginRow): boolean {
    if (row.kind !== 'flow' || row.identity.source !== PI_AI_NS) return false;
    const provider = row.identity.refOrKey;
    // settings seam 缺席 = profile 状态不可观测（降级组合）——不拦（与读失败
    // 同款「不可证 ≠ 过期」；真实接线里 listing 与 begin 共用同一 seam）。
    if (this.deps.settings !== undefined) {
      const read = readPiAiProfilesChecked(this.deps.settings);
      if (read.readable) {
        const profile = read.profiles.get(provider);
        if (profile === undefined) return provider === 'deepseek';
        if (profile.apiKeyEnv !== undefined) return true;
      }
    }
    try {
      const listed = this.deps.authorization?.list();
      // 路由在场性：注册表**非空**且其中无本行 flow key → 确证过期。空表 =
      // 注册表不可观测（降级组合/测试假体），不拦——交给 begin 的真实结果
      // 去呈现（读失败 ≠ 过期）。
      if (listed !== undefined && listed.length > 0 && !listed.some((entry) => entry.key === this.key)) {
        return true;
      }
    } catch {
      // 读失败 ≠ 过期。
    }
    return false;
  }

  /**
   * 过期行的结算：一帧中性「列表已过期」+ 同文案
   * command_result；零 seam begin、零写入。与 {@link finalizeReference}
   * 的「失效行中性结算」同构（outcome failed / tone neutral）。
   */
  private finalizeStaleList(): void {
    if (this.done) return;
    this.done = true;
    this.pendingPrompt = null;
    if (this.muted) return;
    const message = t('login.list.stale');
    this.pushFrame({ phase: 'closed', settled: { outcome: 'failed', message, tone: 'neutral' } });
    this.deps.pushResult(message);
    // 结算终态：登记集合清空（本路径无明文，清空是与其它结算臂的一致性）。
    this.#clearRedactions();
  }


  /**
   * reference 行的登录路径：现读引用名 → 预检（env 来源/只读源不发题、如实
   * 回报；引用已配置 → 中性现状反馈零写零题， / 合同）→ 的
   * secret prompt 单通道拿明文 → **只** `credentials.set(ref,
   * value)`。不写 pi-ai record、不写 profile、不落归属标记；
   * `SETTINGS_CONFLICT` 与本路径无关（零 settings 写入）。全程不触 seam
   * `begin`（flow 会写 record 无人读——`apiKeyEnv` 遮蔽它）。set 后
   * 重读确认（同款保守：调用成功 ≠ 写入成立）。
   */
  private async launchReference(row: LoginRow): Promise<void> {
    this.row = row;
    const credentials = this.deps.credentials;
    // bind（实测）：seam 可能是 class 实例（方法依赖 this）——解构抽取后
    // 裸调用会让 describe/set 里的 `this` 变 undefined（假体箭头函数掩盖了
    // 这一点）。绑定了再调用，行为对其余路径零变化。
    const describeRef = credentials?.describe?.bind(credentials);
    const setRef = credentials?.set?.bind(credentials);
    if (credentials === undefined || describeRef === undefined || setRef === undefined) {
      // 结构性兜底（begin 已把写面缺席挡成 unsupported）：不猜、不落笔。
      this.deps.logger.warn(`[dsh-build-tui] login: reference row ${loginRowFlowKey(row)} rejected — credentials write surface unavailable`);
      this.finalizeReference({ outcome: 'failed', message: t('login.ref.unresolved'), tone: 'neutral' });
      return;
    }
    const ref = this.resolveReferenceRef(row);
    if (ref === undefined || ref.trim().length === 0) {
      // 列表打开后引用名失效（ns/profile 被删、schema 无 credential-ref 叶）：
      // 不猜名、绝不落笔，中性结算。
      this.deps.logger.warn(`[dsh-build-tui] login: reference row ${loginRowFlowKey(row)} has no resolvable ref`);
      this.finalizeReference({ outcome: 'failed', message: t('login.ref.unresolved'), tone: 'neutral' });
      return;
    }
    // 预检（advisory）：env 来源/只读源的 `set` 必被宿主拒绝——不发题、如实
    // 回报（不谎称成功）；引用已配置（有效）→ 同样不发题（见下）。
    // describe 读失败不拦路，交给 set 的真实结果。
    let source: string | undefined;
    let writable: boolean | undefined;
    let configured: boolean | undefined;
    try {
      const info = await describeRef(ref);
      configured = info.configured;
      source = info.source;
      writable = info.writable;
    } catch (error) {
      this.deps.logger.warn(
        this.#redact(
          `[dsh-build-tui] login: describe failed for ${ref}: ${error instanceof Error ? error.message : String(error)}`,
        ),
      );
    }
    if (this.muted || this.done) return;
    if (source === 'env') {
      this.finalizeReference({ outcome: 'failed', message: t('login.ref.env', { ref }), tone: 'neutral' });
      return;
    }
    if (writable === false) {
      this.finalizeReference({ outcome: 'failed', message: t('login.ref.not_writable', { ref }), tone: 'neutral' });
      return;
    }
    // （审计，合同）：引用**已配置（有效）** → 不发 secret 题、
    // 不写引用，只给中性现状提示（不谎称做了任何操作；要更换先 /logout）。
    // 拒写面（env/只读）保持上方既有臂；describe 读失败（configured 不可得）
    // → 照旧发题，交给 set 与事后重读如实呈现（读不到 ≠ 没有有效引用）。
    if (configured === true) {
      this.finalizeReference({ outcome: 'failed', message: t('login.ref.exists', { ref }), tone: 'neutral' });
      return;
    }
    // secret 单通道：prompting 帧（文案点明引用名）→ login-answer 恰好一次
    // 上行；Esc = 拒答（AuthorizationDeclinedError）→ 中性「已取消」（此路径
    // 取消必然未写入——set 只在答案 resolve 之后）。
    const value = await this.promptReferenceSecret(ref).catch(() => null);
    if (value === null) {
      this.finalizeReference({ outcome: 'cancelled', message: t('login.cancelled.plain'), tone: 'neutral' });
      return;
    }
    if (this.muted || this.done) return;
    // answer 之后、set 之前**重核写入目标**——prompt 窗口里
    // 绑定可能已被外部改写/删除，官方 ns 的 schema 也可能变得不再可证单叶
    // （实测：改绑/删绑/变歧义三种局面下答案都曾写进旧目标并谎报成功）。
    // 重核失败 → 零写入、如实呈现（绝不把答案悄悄改投新引用，也不报「已
    // 写入」），请用户重开列表重答；重核通过则照常写（此时当前目标与
    // prompt 点名的 ref 同一，文案照点它）。
    const current = this.resolveReferenceRef(row);
    if (current !== ref) {
      // 这条诊断内插旧/新引用名，而新引用名可能恰好**等于已答明文
      // 或其后缀**（引用名来自 settings 输入，没有任何保证与答案隔离）。
      // 整条插值后的字符串必须过同一个出站脱敏闸（secret 不变量：每一个
      // 出站字符串都过 `#redact`），否则这一步自己就成了泄漏面。
      this.deps.logger.warn(
        this.#redact(
          `[dsh-build-tui] login: reference row ${loginRowFlowKey(row)} target changed during prompt (${ref} → ${current ?? 'none'}); write dropped`,
        ),
      );
      this.finalizeReference({ outcome: 'failed', message: t('login.ref.recheck_failed', { ref }), tone: 'neutral' });
      return;
    }
    try {
      await setRef(ref, value);
    } catch (error) {
      // 宿主拒绝（env 遮蔽竞态、store 只读等）：如实回报，不报成功。message
      // 可能反射已答明文（同因）——插值后整体过闸。
      const message = error instanceof Error ? error.message : String(error);
      this.deps.logger.warn(this.#redact(`[dsh-build-tui] login: set failed for ${ref}: ${message}`));
      this.finalizeReference({
        outcome: 'failed',
        message: this.#redact(t('login.ref.set_failed', { ref, message })),
        tone: 'error',
      });
      return;
    }
    // 事后重读确认；读不到 → 不把 set 成功说成写入成功。
    let confirmed: boolean | undefined;
    try {
      confirmed = (await describeRef(ref)).configured;
    } catch {
      confirmed = undefined;
    }
    if (this.muted || this.done) return;
    if (confirmed !== true) {
      this.finalizeReference({ outcome: 'failed', message: t('login.ref.unconfirmed', { ref }), tone: 'neutral' });
      return;
    }
    // 成功只说可确证事实：引用已写入（点引用名）；不推断路由可用性、不进
    // 自动启用（key 臂无 profile 无标记）。
    this.finalizeReference({ outcome: 'authorized', message: t('login.ref.written', { ref }), tone: 'success' });
  }

  /**
   * key 臂的引用名现读（写入前后各一次，不认列表时刻的旧快照）：pi-ai
   * profile 行走 `readPiAiProfiles`（同一套读取），DeepSeek 官方行走
   * `readOfficialKeyRef`—— / 起官方通道的行资格（ns schema 的
   * credential-ref 叶子可证恰好一个）折进同一读取：可证 ≠1 → 不给写入目标。
   * 启动解析据此拦「打开列表后 schema 已变歧义」的局面；answer 后的重核
   * 据此拦「prompt 窗口内改绑/删绑/变歧义」的局面。
   */
  private resolveReferenceRef(row: LoginRow): string | undefined {
    if (row.identity.source === PI_AI_NS) {
      return readPiAiProfiles(this.deps.settings).get(row.identity.refOrKey)?.apiKeyEnv;
    }
    if (row.identity.source === DEEPSEEK_OFFICIAL_NS) {
      return readOfficialKeyRef(this.deps.settings, DEEPSEEK_OFFICIAL_NS).ref;
    }
    return undefined;
  }

  /** key 臂的 secret prompt：复用 的 prompting 帧与受控 Promise（无
   * signal——本路径没有 flow 撤题，取消只来自用户 Esc/交接）。 */
  private promptReferenceSecret(ref: string): Promise<string> {
    return new Promise<string>((resolve, reject) => {
      this.pushFrame({
        phase: 'prompting',
        prompt: { kind: 'secret', message: this.#redact(t('login.ref.prompt', { ref })) },
      });
      this.pendingPrompt = { kind: 'secret', resolve, reject };
    });
  }

  /**
   * key 臂的结算：与 {@link finalize} 同构的呈现（closed 帧 + 一行
   * command_result），无 record 语义——不重读 record、不进自动启用、取消
   * 不做写入核查（set 只在答案之后，取消必然未写入，中性「已取消」即可证）。
   */
  private finalizeReference(settled: {
    outcome: 'authorized' | 'cancelled' | 'failed';
    message: string;
    tone: 'success' | 'neutral' | 'error';
  }): void {
    if (this.done) return;
    this.done = true;
    this.pendingPrompt = null;
    if (this.muted) return;
    // 出站最后一道闸（规则，不例外）：答案可能被反射进任何文案。
    const presented = this.#redact(settled.message);
    this.pushFrame({ phase: 'closed', settled: { outcome: settled.outcome, message: presented, tone: settled.tone } });
    this.deps.pushResult(presented, settled.tone === 'neutral' ? undefined : settled.tone);
    // 结算终态：登记集合清空（不跨尝试、不持久）。
    this.#clearRedactions();
  }

  /**
   * 在飞重入的静默半程：`cancel(key)` → 只监听一次 `authorization/settled`
   * （带有限超时）。残留尝试的这次结算**不产生任何呈现**（新尝试的帧随后
   * 到达）；settled 迟迟不到只报一行 warning，不做等待循环。
   */
  private quiesce(key: string): Promise<void> {
    const timeoutMs = this.deps.settledWaitMs ?? DEFAULT_SETTLED_WAIT_MS;
    return new Promise<void>((resolve) => {
      let finished = false;
      let off: (() => void) | undefined;
      const finish = (): void => {
        if (finished) return;
        finished = true;
        clearTimeout(timer);
        off?.();
        resolve();
      };
      const timer = setTimeout(() => {
        if (finished) return;
        finished = true;
        off?.();
        this.deps.logger.warn(
          this.#redact(
            `[dsh-build-tui] login: previous attempt for ${key} did not settle within ${timeoutMs}ms; starting anyway`,
          ),
        );
        resolve();
      }, timeoutMs);
      timer.unref?.();
      off = this.deps.onSettled((settledKey) => {
        if (settledKey !== key) return;
        finish();
      });
      try {
        this.deps.authorization?.cancel(key);
      } catch {
        finish();
      }
    });
  }


  private onNotify(notice: LoginNotice): void {
    if (this.muted || this.done) return;
    // flow 已拿到答案，notice 的任何字段都可能被它反射——三个字段逐一
    // 过闸（动态反例正是这三个字段）。
    this.pushFrame({
      phase: 'waiting_browser',
      browser: {
        message: this.#redact(notice.message),
        canCancel: true,
        ...(notice.url === undefined ? {} : { url: this.#redact(notice.url) }),
        ...(notice.code === undefined ? {} : { code: this.#redact(notice.code) }),
      },
    });
  }

  private onPrompt(prompt: LoginPromptRequest): Promise<string> {
    if (this.muted || this.done) {
      // 被交接/已死桥的 prompt：按非 decline 拒绝（宿主不得误读成人说不要）。
      return Promise.reject(new Error('login attempt is no longer presented'));
    }
    // 顺序防御：上一个 prompt 还挂着又来一个（flow 侧竞速违例）→ 旧的按
    // 撤题处理（非 decline），不 accumul 两份待答。
    const previous = this.pendingPrompt;
    if (previous !== null) {
      this.pendingPrompt = null;
      previous.reject(new Error('login prompt superseded by a newer prompt'));
    }
    const promptSection: LoginAttemptPayload['prompt'] =
      prompt.kind === 'select'
        ? {
            kind: 'select',
            message: this.#redact(prompt.message),
            options: prompt.options.map((option) => ({
              // ⚠️ 已知例外（唯一不脱敏的字段）：`option.id`
              // 不脱敏——select 的答案就是 id，Rust 原样回传（合同 §4），
              // 脱敏会改写回传值、破坏选择回路；同一理由它也不进脱敏集合
              // （`answer()`）。id 不是用户明文，是 flow 自报的选项标识。
              // label/description 是纯展示面，必须脱敏。
              id: option.id,
              label: this.#redact(option.label),
              ...(option.description === undefined ? {} : { description: this.#redact(option.description) }),
            })),
          }
        : {
            kind: prompt.kind,
            message: this.#redact(prompt.message),
            ...(prompt.placeholder === undefined ? {} : { placeholder: this.#redact(prompt.placeholder) }),
          };
    this.pushFrame({ phase: 'prompting', prompt: promptSection });
    return new Promise<string>((resolve, reject) => {
      this.pendingPrompt = { kind: prompt.kind, resolve, reject };
      // flow 撤题（竞速败臂）：绝不能 reject AuthorizationDeclinedError ——
      // 宿主会把 decline 折成 cancelled，把真正的失败误读成人说不要。
      prompt.signal?.addEventListener(
        'abort',
        () => {
          if (this.pendingPrompt?.reject !== reject) return;
          this.pendingPrompt = null;
          reject(new Error('login prompt withdrawn by its own signal'));
        },
        { once: true },
      );
    });
  }

  // 内部：结算与迟到写入

  private async onRecordUpdated(key: string): Promise<void> {
    // record-updated 只带 key 无尝试身份。呈现窗口三分：
    // 尝试未结算：静默（结算面会陈述结果）。 起该事件也不再作门槛②
    //   证据（宿主同值 modifyRecord 也发事件， ——原旗标已删）；
    // finalize 窗口：置旗标留痕，结算呈现后补报（不得既不记也不呈现）；
    // 结算后：逐事件重读呈现（合同）。每个事件对应一次真实变化，逐条
    //   呈现，不做状态去重（true→true 的改写也是变化）。
    if (this.muted || key !== this.key) return;
    if (!this.done) return;
    if (this.finalizing) {
      this.recordChangedDuringFinalize = true;
      return;
    }
    await this.presentLateRecordChange();
  }

  /** 迟到变化的事实呈现：重读 configured，二选一（变化/已删除），不归因。 */
  private async presentLateRecordChange(): Promise<void> {
    const configured = await this.readConfigured();
    if (this.muted || configured === undefined) return;
    // 按可确证事实措辞，不归因（12c：外部编辑与已取消 flow 的迟到写入
    // 呈现一致；不写「你的登录已完成」）。出站一律过闸（统一规则，
    // 固定文案也不例外）。
    this.deps.pushResult(this.#redact(configured ? t('login.record.changed_after') : t('login.record.deleted')));
  }

  private async finalize(
    outcome: 'authorized' | 'cancelled' | 'failed',
    errorMessage?: string,
  ): Promise<void> {
    if (this.done) return;
    this.done = true;
    this.finalizing = true;
    this.pendingPrompt = null;
    try {
      if (this.muted) return;
      let message: string;
      let tone: 'success' | 'neutral' | 'error';
      if (outcome === 'authorized') {
        // 成功只说可确证事实。pi-ai flow 臂进 自动启用（三门槛 + 两笔
        // 写入 + 四格矩阵，文案随矩阵走——全成才说「已为你启用该路由」）；
        // 账号臂/其它 scope 不进（零 TUI 写入），维持「该凭据已写入」。
        const enable = await this.runAutoEnable();
        message = enable?.message ?? t('login.settled.authorized');
        tone = enable?.tone ?? 'success';
      } else if (outcome === 'cancelled') {
        // 12b2：settled 后必须重读该凭据键。记录出现了 → 「已取消，
        // 但该凭据仍被写入了；可用 /logout 删除」；绝不出现「已取消，未
        // 写入」。中性、无错误色。
        const now = await this.readConfigured();
        const appeared = now === true && this.baselineConfigured !== true;
        message = appeared ? t('login.cancelled.written') : t('login.cancelled.plain');
        tone = 'neutral';
      } else {
        // errorMessage 可能反射已答明文——插值后整体过闸，
        // 而不是只滤插值片段（前缀文案同样不放过任何登记片段）。
        message = this.#redact(t('login.settled.failed', { message: errorMessage ?? '' }));
        tone = 'error';
      }
      // 出站最后一道闸对三个分支统一生效（成功/取消文案来自固定 i18n
      // 与 模块，统一过闸是规则，不是额外判断）。
      const presented = this.#redact(message);
      this.pushFrame({ phase: 'closed', settled: { outcome, message: presented, tone } });
      this.deps.pushResult(presented, tone === 'neutral' ? undefined : tone);
    } finally {
      this.finalizing = false;
      // finalize 窗口里到达的 record 变化必须留痕——结算呈现已出，这里
      // 重读补一条事实（「之后又变化/已被删除」），不得既不记也不呈现。
      if (this.recordChangedDuringFinalize) {
        this.recordChangedDuringFinalize = false;
        if (!this.muted) await this.presentLateRecordChange();
      }
      // 结算终态：呈现已出，登记集合清空（不跨尝试、不持久）。
      this.#clearRedactions();
    }
  }

  /**
   * 成功路径接线：authorized 后跑自动启用（三门槛 + 两笔写入 + 四格
   * 矩阵）。只有 pi-ai flow 行进模块（账号臂零 TUI 写入；reference 臂不进
   * begin 管道；其它 scope 无目录 id 可启用）。模块本身绝不抛错，这里再
   * 兜一层：任何意外 → 维持「该凭据已写入」默认文案（不把自动启用的失败
   * 误报成登录失败）。
   */
  private async runAutoEnable(): Promise<LoginAutoEnableOutcome | null> {
    const autoEnable = this.deps.autoEnable;
    const row = this.row;
    if (autoEnable === undefined || row === null || this.key === null) return null;
    if (row.kind !== 'flow' || row.identity.source !== 'llm-pi-ai') return null;
    try {
      return await autoEnable.run({
        flowKey: this.key,
        catalogId: row.identity.refOrKey,
        baselineConfigured: this.baselineConfigured,
        nowConfigured: await this.readConfigured(),
      });
    } catch (error) {
      this.deps.logger.warn(
        this.#redact(
          `[dsh-build-tui] login auto-enable crashed (kept as credential-written): ${
            error instanceof Error ? error.message : String(error)
          }`,
        ),
      );
      return null;
    }
  }

  private async readConfigured(): Promise<boolean | undefined> {
    if (this.key === null || this.deps.credentials === undefined) return undefined;
    try {
      return (await this.deps.credentials.describeRecord(this.key)).configured;
    } catch {
      return undefined;
    }
  }

  /** 推一帧全量快照（revision 自增；写回经注入的 pushControl 完成）。 */
  private pushFrame(section: Omit<LoginAttemptPayload, 'revision'>): void {
    this.revision += 1;
    const payload: LoginAttemptPayload = { revision: this.revision, ...section };
    this.deps.pushControl({
      seq: RESYNC_CONTROL_SEQ,
      kind: 'login_attempt',
      payload: payload as unknown as JsonValue,
      control: true,
    });
  }
}
