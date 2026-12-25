/**
 * `/login` `/logout` 的统一行身份模型与登录列表构建。
 *
 * 本模块只读宿主活面（`ctx.authorization.list()`、`ctx.credentials`
 * describe 面、`ctx.settings.describe()`），不做任何写入——登录尝试本体
 * （begin/prompt/flow/写入/登出删除/账号臂）是下一片（LoginBridge）的事。
 *
 * 行模型：
 * - **flow 行**：`ctx.authorization.list()` 每条 entry 的每个
 *   `(provider, method)` 一行；`deepseek-account-platform/default` 的行是
 *   `kind: 'account'`（label「DeepSeek」，宿主账号臂；状态取自公开
 *   `getState()` seam 的已登录/未登录/状态未知）。
 * - **reference 行**：`llm-pi-ai.providers.<id>` 带 `apiKeyEnv`（describe()
 *   字段优先，缺失时回退 schema `credential-ref` 叶子的 `meta.default`）
 *   且该 provider 没有（可跑的）flow 行。profile 带 `apiKeyEnv` 的 provider
 *   不跑 flow（record 无人读）——它的 flow 行过滤、由本行顶替（走引用）。
 * - **DeepSeek 双轴**：`llm-pi-ai.providers.deepseek` 不存在 →
 *   `llm-pi-ai/deepseek` flow 行过滤（原生账号行顶替）；存在且不带
 *   `apiKeyEnv` → 保留且可登；存在且带 `apiKeyEnv` → 不跑 flow（走引用，
 *   flow 行过滤、reference 行顶替）。
 * **状态语义**：状态按证据轴分开陈述——账号行
 *   只据宿主账号视图（`getState()` 的 `credential-stored`/`signed-out`）；
 *   key 行（flow record / reference）只陈述已配置/未配置，record 在而
 *   profile 缺时是「已配置未启用」（Enter 只补写 profile、不重新登录）。
 *   任何读取失败或 seam 缺席都是显式 `unknown`——绝不把不可观测说成未
 *   登录/已登录，凭据存在也不代表远端有效。呈现面只据这些事实：已登录/
 *   已配置给 ✓，未配置/未登录不写字样，未知给 ? 并带图例（见 `login_picker`）。
 * **行序（反馈）**：已登录/已配置（含已配置未启用）
 *   的行排在前面，其余在后；稳定分组，组内保持注册序 × method 序，不改行
 *   身份。排序只在 {@link buildLoginListingEvent} 做这一次，Rust 照载荷序
 *   渲染，不在呈现层重复排序。
 *
 * 统一行身份 `{provider, source, refOrKey, method?}` → 稳定 `id`：同一次
 * 会话内推导是纯函数，跨帧不变；Rust 原样回显（`login-select.rowId`），
 * 不解释其内容。
 */
import { isCredentialRefName } from '@deepseek-ai/dsh-credentials';
import { RESYNC_CONTROL_SEQ } from './types.js';
import { t } from './i18n.js';
/** 宿主账号臂的 seam flow key（挂载即注册；登入/登出走 startSignIn/signOut）。 */
export const ACCOUNT_FLOW_KEY = 'deepseek-account-platform/default';
/** pi-ai 适配器的 settings 命名空间（profile 段 `providers.<id>`）。 */
export const PI_AI_NS = 'llm-pi-ai';
/**
 * 身份 → 稳定 id。推导规则：每段 `encodeURIComponent` 后以 `:` 联接——编码
 * 保证段内不出现分隔符（编码可逆、联接单射），推导是纯函数，因此同一次
 * 会话内跨帧稳定。段取值来自 credentialKey 语法段与 flow 自报的 method id，
 * 不携带任何凭据值。
 */
export function loginRowId(identity) {
    return [
        encodeURIComponent(identity.provider),
        encodeURIComponent(identity.source),
        encodeURIComponent(identity.refOrKey),
        identity.method === undefined ? '' : encodeURIComponent(identity.method),
    ].join(':');
}
/** `loginRowId` 的逆变换；畸形 id（本模块不产出）返回 null，调用方跳过。 */
export function decodeLoginRowId(id) {
    const parts = id.split(':');
    if (parts.length !== 4)
        return null;
    try {
        return {
            provider: decodeURIComponent(parts[0]),
            source: decodeURIComponent(parts[1]),
            refOrKey: decodeURIComponent(parts[2]),
            ...(parts[3] === '' ? {} : { method: decodeURIComponent(parts[3]) }),
        };
    }
    catch {
        return null;
    }
}
/** 折成合同 §1 的 `list.rows` DTO（id 由身份推导，detail/status 缺席即省略）。 */
export function toLoginRowDto(row) {
    return {
        id: loginRowId(row.identity),
        label: row.label,
        ...(row.detail === undefined ? {} : { detail: row.detail }),
        kind: row.kind,
        ...(row.status === undefined ? {} : { status: row.status }),
    };
}
/** CredentialKey 联接形 → `{scope, id}`；不是两段语法 → null。 */
function parseCredentialKeyString(key) {
    const slash = key.indexOf('/');
    if (slash <= 0 || slash === key.length - 1)
        return null;
    return { scope: key.slice(0, slash), id: key.slice(slash + 1) };
}
function scanCredentialRefLeaves(schema) {
    let count = 0;
    let singleDefault;
    const walk = (node, depth) => {
        if (depth > 12 || node === null || typeof node !== 'object')
            return;
        if (Array.isArray(node)) {
            for (const item of node)
                walk(item, depth + 1);
            return;
        }
        const record = node;
        const meta = record.meta !== null && typeof record.meta === 'object'
            ? record.meta
            : undefined;
        const role = record.role ?? meta?.role;
        if (role === 'credential-ref') {
            count += 1;
            const fallback = meta?.default ?? record.default;
            if (typeof fallback === 'string' && isCredentialRefName(fallback))
                singleDefault = fallback;
        }
        for (const [key, value] of Object.entries(record)) {
            // meta 是注解容器，不作为子树下钻（否则叶子会被 meta 重复计数）。
            if (key === 'meta')
                continue;
            if (value !== null && typeof value === 'object')
                walk(value, depth + 1);
        }
    };
    walk(schema, 0);
    return { count, singleDefault };
}
export function schemaCredentialRefDefault(schema) {
    const scan = scanCredentialRefLeaves(schema);
    return scan.count === 1 ? scan.singleDefault : undefined;
}
/**
 * schema 里 `role: 'credential-ref'` 叶子的实测数量（计数核对
 * 的地基）。schema 不可得（describe 未携带该字段）→ undefined——与「可证
 * 零叶」分道：前者是**不可观测**（降级组合），后者是**可证不合格**；两者的
 * 处置合同见 {@link readOfficialKeyRef}。
 */
export function countCredentialRefLeaves(schema) {
    if (schema === undefined || schema === null)
        return undefined;
    return scanCredentialRefLeaves(schema).count;
}
function asSchemaSection(value) {
    return value !== null && typeof value === 'object' && !Array.isArray(value)
        ? value
        : undefined;
}
/**
 * schema 节点解析：宿主 `describe()` 的实测形状是 schemastery 引用化 JSON
 * （`{uid, refs}`，seam-facts §5）——形状值是 ref id（number），真节点在
 * `refs` 表；朴素/fixture 形状里节点就是值本身。
 */
function schemaNode(schema, at) {
    if (at !== null && typeof at === 'object')
        return asSchemaSection(at);
    if (typeof at === 'number' || typeof at === 'string') {
        const refs = asSchemaSection(schema.refs);
        return refs === undefined ? undefined : asSchemaSection(refs[String(at)]);
    }
    return undefined;
}
/**
 * 节点的具名字段：schemastery object 的 named fields 在 `dict`（实测形状），
 * 仓库惯例的具名子段在 `children`，朴素形状直接是节点属性；命中即解析。
 */
function schemaField(schema, node, name) {
    for (const holder of [asSchemaSection(node.dict), asSchemaSection(node.children), node]) {
        if (holder === undefined || holder[name] === undefined)
            continue;
        return schemaNode(schema, holder[name]);
    }
    return undefined;
}
/**
 * pi-ai profile 子树的 `apiKeyEnv` schema 回退：只认
 * `providers` dict 的**条目模板**——即每个 provider 的 profile 段共享的那
 * 个 schema 节点——里名为 `apiKeyEnv` 的 `credential-ref` 叶子 default。
 *
 * 为什么不做 ns 级全树深搜：`providers` 是 dict，llm-pi-ai 的 schema 是
 * **全部 provider 共享**的模板；在全 ns schema 上深搜 `credential-ref`
 * （旧路径直接过 {@link schemaCredentialRefDefault}），宿主任一版本往
 * schema 里加任何一个带 default 的 credential-ref 字段（不必是 apiKeyEnv），
 * 该 default 就会扩散给**所有**没写 apiKeyEnv 的 profile——所有 provider
 * 的引用行与 key 臂写入目标都指到同一个 ref：跨 provider 扩散 = 写错目标
 * （探针实证）。因此回退只在 profile 子树内按字段名取叶；找不到就
 * undefined，绝不落任何共享默认值。
 */
export function schemaPiAiProfileApiKeyEnvDefault(schema) {
    const root = asSchemaSection(schema);
    if (root === undefined)
        return undefined;
    // 形状根：引用化形状 = refs[uid]；朴素形状 = 根本身。
    const shape = (typeof root.uid === 'number' ? schemaNode(root, root.uid) : undefined) ?? root;
    const providers = schemaField(root, shape, 'providers');
    if (providers === undefined)
        return undefined;
    // dict 条目模板：schemastery dict = `inner`（实测）；防御位 = `dict` 或
    // providers 节点本身就是模板（朴素形状）。
    const template = schemaNode(root, providers.inner) ??
        schemaNode(root, providers.dict) ??
        (providers.apiKeyEnv !== undefined ? providers : undefined);
    if (template === undefined)
        return undefined;
    const leaf = schemaField(root, template, 'apiKeyEnv');
    if (leaf === undefined)
        return undefined;
    const meta = asSchemaSection(leaf.meta);
    if ((leaf.role ?? meta?.role) !== 'credential-ref')
        return undefined;
    const raw = meta?.default ?? leaf.default;
    if (typeof raw !== 'string')
        return undefined;
    return isCredentialRefName(raw) ? raw : undefined;
}
/** profile 段读取的唯一实现（三态）；display 面经
 * {@link readPiAiProfiles} 消费其降级视图，删除面必须消费完整三态。 */
export function readPiAiProfilesChecked(settings) {
    const out = new Map();
    if (settings === undefined)
        return { readable: true, profiles: out };
    let descriptor;
    try {
        descriptor = settings.describe().find((d) => d.ns === PI_AI_NS);
    }
    catch {
        // 读失败与「明确没有」分道——登出删除路径据此零删除。
        return { readable: false, profiles: out };
    }
    if (descriptor === undefined)
        return { readable: true, profiles: out };
    const value = descriptor.value;
    const providers = value?.providers;
    if (providers === null || typeof providers !== 'object')
        return { readable: true, profiles: out };
    for (const [id, section] of Object.entries(providers)) {
        const raw = section !== null && typeof section === 'object'
            ? section.apiKeyEnv
            : undefined;
        // Only absence permits a schema fallback. Never normalize an explicit
        // binding into a different reference from the one the host reads.
        const candidate = raw === undefined ? schemaPiAiProfileApiKeyEnvDefault(descriptor.schema) : raw;
        if (candidate !== undefined && (typeof candidate !== 'string' || !isCredentialRefName(candidate))) {
            out.set(id, { profileExists: true, apiKeyEnv: '', refInvalid: true });
        }
        else {
            out.set(id, { profileExists: true, ...(candidate === undefined ? {} : { apiKeyEnv: candidate }) });
        }
    }
    return { readable: true, profiles: out };
}
/** 读 `llm-pi-ai` 的 profile 段；settings 缺席/无该 ns → 空 Map（无 profile）。
 * （登出目标集合与引用名现读复用同一路径，不写第二套读取。
 * 作为 {@link readPiAiProfilesChecked} 的 display 降级视图——读失败
 * 在此仍呈现为空 Map（列表 fail-open），删除面必须直接用三态版本。） */
export function readPiAiProfiles(settings) {
    return readPiAiProfilesChecked(settings).profiles;
}
async function describeRecordConfigured(credentials, key) {
    if (credentials === undefined)
        return undefined;
    try {
        return (await credentials.describeRecord(key)).configured;
    }
    catch {
        return undefined;
    }
}
async function describeRefConfigured(credentials, ref) {
    if (credentials === undefined)
        return undefined;
    try {
        return (await credentials.describe(ref)).configured;
    }
    catch {
        return undefined;
    }
}
/**
 * 账号行状态的唯一读取点：只消费公开 `getState()` seam。`credential-stored`
 * → 已登录、`signed-out` → 未登录；seam 缺席或读失败 → `unknown`（不可观测
 * 绝不冒充任何一种确定状态）。列表只读事实，不发起任何登录动作。
 */
async function readAccountStatus(account) {
    if (account === undefined)
        return 'unknown';
    try {
        return (await account.getState()).status === 'credential-stored' ? 'signed-in' : 'signed-out';
    }
    catch {
        return 'unknown';
    }
}
/**
 * 构建登录列表行（只读）。`ctx.authorization` 缺失 → 返回 null（调用方给
 * 中性降级）；credentials 缺失/读失败 → 该行状态显式为 `unknown`（不省略、
 * 不冒充未配置），账号状态经 `ctx.account.getState()` 读取。
 * 行序：flow/account 行按 `list()` 注册序 × method 序，reference 行按
 * profile 段键序 —— 确定性，跨帧稳定。
 */
export async function buildLoginRows(ctx,
// state 形参为下一片 LoginBridge 预留（在飞尝试的行内标记）； 只读活面，
// 不消费进程状态。
_state) {
    const authorization = ctx.authorization;
    if (authorization === undefined)
        return null;
    let entries;
    try {
        entries = authorization.list();
    }
    catch {
        return null;
    }
    const profiles = readPiAiProfiles(ctx.settings);
    const rows = [];
    /** 有「可跑 flow 行」存活的 pi-ai provider id（reference 行的排除条件）。 */
    const providersWithFlowRows = new Set();
    // 账号状态只为真正存在的账号行读取（一次列表一次）。
    const hasAccountRow = entries.some((entry) => entry.key === ACCOUNT_FLOW_KEY);
    const accountStatus = hasAccountRow ? await readAccountStatus(ctx.account) : undefined;
    for (const entry of entries) {
        for (const method of entry.methods) {
            if (entry.key === ACCOUNT_FLOW_KEY) {
                rows.push({
                    identity: { provider: 'deepseek', source: 'deepseek-account-platform', refOrKey: 'default', method: method.id },
                    kind: 'account',
                    label: 'DeepSeek',
                    detail: method.label,
                    status: accountStatus,
                });
                continue;
            }
            const parsed = parseCredentialKeyString(entry.key);
            if (parsed === null || parsed.scope !== PI_AI_NS)
                continue;
            const provider = parsed.id;
            const profile = profiles.get(provider);
            // flow 行通用规则：profile 带 apiKeyEnv → 不跑 flow（record 无人读），
            // 该 provider 的入口由 reference 行顶替（走引用）。
            if (profile?.apiKeyEnv !== undefined)
                continue;
            // DeepSeek 双轴：profile 不存在 → flow 行过滤（原生账号行顶替）。
            if (provider === 'deepseek' && profile === undefined)
                continue;
            providersWithFlowRows.add(provider);
            const recordConfigured = await describeRecordConfigured(ctx.credentials, entry.key);
            rows.push({
                identity: { provider, source: parsed.scope, refOrKey: parsed.id, method: method.id },
                kind: 'flow',
                label: entry.label,
                detail: method.label,
                status: recordConfigured === undefined
                    ? 'unknown'
                    : recordConfigured
                        ? profile === undefined
                            ? 'configured-not-enabled'
                            : 'configured'
                        : 'not-configured',
            });
        }
    }
    for (const [provider, profile] of profiles) {
        if (profile.refInvalid)
            continue;
        if (profile.apiKeyEnv === undefined)
            continue;
        if (providersWithFlowRows.has(provider))
            continue;
        const refConfigured = await describeRefConfigured(ctx.credentials, profile.apiKeyEnv);
        rows.push({
            identity: { provider, source: PI_AI_NS, refOrKey: provider },
            kind: 'reference',
            label: provider,
            detail: profile.apiKeyEnv,
            status: refConfigured === undefined ? 'unknown' : refConfigured ? 'configured' : 'not-configured',
        });
    }
    return rows;
}
/** 可用的那一组：已登录 / 已配置（含已配置未启用）——与呈现面的 ✓ 同一判据。 */
function statusIsReady(status) {
    return status === 'signed-in' || status === 'configured' || status === 'configured-not-enabled';
}
/**
 * 登录列表行序（反馈）：可用的行优先，未配置/未登录/
 * 状态未知在后。**稳定**分组——组内保持调用方给的相对序（flow 注册序 ×
 * method 序、reference profile 键序），行身份与相对序都不被改写，因此
 * `/login <provider>` 的精确命中集与 Enter 回传的 id 完全不受影响。
 *
 * 只在这里排一次：Rust 的呈现层按载荷序渲染（合同「载荷序 = 展示序」），
 * 不做第二遍排序，避免多处排序给出不同顺序。
 */
export function orderLoginRows(rows) {
    return [...rows.filter((row) => statusIsReady(row.status)), ...rows.filter((row) => !statusIsReady(row.status))];
}
/**
 * 构造 `login_attempt` 的 `phase: 'listing'` 全量快照控制事件（合同 §1）：
 * `seq` 用 RESYNC_CONTROL_SEQ 哨兵、`control: true`。零行给中性 emptyHint。
 * 行序在这里统一由 {@link orderLoginRows} 定稿（唯一的排序点）。
 */
export function buildLoginListingEvent(rows, revision, filter) {
    const ordered = orderLoginRows(rows);
    const payload = {
        revision,
        phase: 'listing',
        list: {
            // Optional presentation hint; older consumers ignore it, absent = login.
            action: 'login',
            rows: ordered.map(toLoginRowDto),
            filter,
            ...(ordered.length === 0 ? { emptyHint: t('login.list.empty') } : {}),
        },
    };
    return {
        seq: RESYNC_CONTROL_SEQ,
        kind: 'login_attempt',
        payload: payload,
        control: true,
    };
}
/**
 * 中性降级：`ctx.authorization` 缺失（组合未启用该 seam）时的一行
 * `command_result`，不崩、不推 login_attempt（buildPermissionPickerEvent
 * 的「不可用回退 command_result」同款）。
 */
export function buildLoginUnavailableEvent() {
    return {
        seq: RESYNC_CONTROL_SEQ,
        kind: 'command_result',
        payload: { text: t('login.unavailable') },
        control: true,
    };
}
/**
 * `/login <provider>` 命中多个方式时的开层形态：把**宿主已命中的行**交给
 * Rust 作为初始可见集（`list.focusIds`），同时把 provider 词放进搜索框
 * （`list.filter`）作为可见的筛选上下文。
 *
 * 为什么不是只塞 filter：按名命中是「解码后的 provider/label 精确匹配」，
 * 而搜索是子串匹配——`openai` 会连带 `openai-codex` 的行，id 的编码字符
 * （如 `%20`）也可能让精确命中反被过滤掉。`focusIds` 是命中事实的单一
 * 语义：初始可见集与光标因此严格属于该 provider。用户一旦清空/编辑搜索，
 * focus 集即失效，回到常规子串搜索自然浏览完整行表。行表、行 id、
 * revision、emptyHint 全部原样保留，Enter 仍回传原行身份；非 listing 帧
 * （中性降级 command_result）原样返回。
 */
export function loginListingWithFocus(event, filter, rowIds) {
    if (event.kind !== 'login_attempt')
        return event;
    const payload = event.payload;
    if (payload.list === undefined)
        return event;
    return {
        ...event,
        payload: {
            ...payload,
            list: { ...payload.list, filter, focusIds: [...rowIds] },
        },
    };
}
/**
 * 由稳定行 id 复原行的最小形态（`LoginBridge` 的 `resolveRow` 地基）：
 * 身份四元组经 `decodeLoginRowId` 可逆解码；`kind` 由身份推导 —— scope 为
 * 账号平台即 account 行、带 method 即 flow 行、同 scope 无 method 即
 * reference 行。`label` 取 provider 名（begin 管道只消费身份，label 仅为
 * 类型完备）。畸形 id → null，调用方按不可登处理。
 */
export function loginRowFromRowId(rowId) {
    const identity = decodeLoginRowId(rowId);
    if (identity === null)
        return null;
    const kind = identity.source === 'deepseek-account-platform'
        ? 'account'
        : identity.method !== undefined
            ? 'flow'
            : 'reference';
    return { identity, kind, label: identity.provider };
}
/** 行的 seam 尝试键（账号行即 `deepseek-account-platform/default`；其余同式）。 */
export function loginRowFlowKey(row) {
    return `${row.identity.source}/${row.identity.refOrKey}`;
}
/**
 * DeepSeek 官方 key 通道的 settings 命名空间（`credential-ref` 叶子所在
 * ns）。与 `src/login-logout.ts` 的私有常量同值——该文件不在本片可改清单，
 * 唯一导出先落这里，后继片把登出侧收敛到本处。
 */
export const DEEPSEEK_OFFICIAL_NS = 'llm-deepseek';
/**
 * 读一个 ns 的 `apiKeyEnv` 引用名（11 的读取路径；引用名解析的唯一实
 * 现）：`describe()` 条目的 `value.apiKeyEnv`（生效值，含 default 与用户
 * 覆写——用户改过则跟随用户的值）优先，缺失时回退该 ns schema `credential-ref`
 * 叶子的 `meta.default`（{@link schemaCredentialRefDefault}；恰好一个叶子
 * 才取，零/多不猜）。
 *
 * 本函数只回答「写到哪个 ref」；**行资格判定**（schema 的
 * credential-ref 叶子必须可证恰好一个，生效值在场也绕不过计数）在
 * {@link readOfficialKeyRef}——两者共用 descriptor 上的同一套读取。
 */
export function readNamespaceApiKeyRef(settings, ns) {
    if (settings === undefined)
        return undefined;
    let descriptor;
    try {
        descriptor = settings.describe().find((entry) => entry.ns === ns);
    }
    catch {
        return undefined;
    }
    if (descriptor === undefined)
        return undefined;
    return namespaceApiKeyRefFromDescriptor(descriptor);
}
/** Shared host reference grammar; only absent values may use the default. */
function namespaceApiKeyRefFromDescriptor(descriptor) {
    const raw = descriptor.value !== null && typeof descriptor.value === 'object'
        ? descriptor.value.apiKeyEnv
        : undefined;
    const candidate = raw === undefined ? schemaCredentialRefDefault(descriptor.schema) : raw;
    return typeof candidate === 'string' && isCredentialRefName(candidate) ? candidate : undefined;
}
export function readOfficialKeyRef(settings, ns) {
    if (settings === undefined)
        return { eligible: false };
    let descriptor;
    try {
        descriptor = settings.describe().find((entry) => entry.ns === ns);
    }
    catch {
        return { eligible: false };
    }
    if (descriptor === undefined)
        return { eligible: false };
    const leafCount = countCredentialRefLeaves(descriptor.schema);
    // 计数核对与取值分道：可证 ≠1 即停用，生效值在场也不放行。
    if (leafCount !== undefined && leafCount !== 1)
        return { eligible: false, leafCount };
    const ref = namespaceApiKeyRefFromDescriptor(descriptor);
    const raw = descriptor.value?.apiKeyEnv;
    const candidate = raw === undefined ? schemaCredentialRefDefault(descriptor.schema) : raw;
    return {
        eligible: ref !== undefined,
        ...(leafCount === undefined ? {} : { leafCount }),
        ...(ref === undefined ? {} : { ref }),
        ...(candidate !== undefined && ref === undefined ? { refInvalid: true } : {}),
    };
}
/**
 * `/login <provider>` 的按名解析（第二个词永按 provider 名解析、绝不当密钥
 * 值）：对 listing 帧的行做大小写不敏感匹配（identity 的 provider 段或行
 * label）。返回按序命中行。
 *
 * `foldMethods`（默认 true，`/logout` 的目标集合语义）把同
 * `(provider, source, refOrKey)` 的多方法折叠成一行——登出目标不随 method
 * 变化。`/login` 传 false：**同一 provider 的每个方式都是独立入口**，多个
 * 命中时调用方先开列表让用户选（交互：多方式先选择，不猜）。
 */
export function matchLoginRowsByProvider(event, word, options = {}) {
    const foldMethods = options.foldMethods ?? true;
    const payload = event.payload;
    const rows = payload.list?.rows ?? [];
    const seenIdentity = new Set();
    const hits = [];
    for (const row of rows) {
        const identity = decodeLoginRowId(row.id);
        const provider = (identity?.provider ?? '').toLowerCase();
        if (word !== provider && word !== row.label.toLowerCase())
            continue;
        if (!foldMethods) {
            hits.push(row);
            continue;
        }
        // 方法维度折叠：同 (provider, source, refOrKey) 只留第一行。
        const methodless = `${identity?.provider ?? ''}\u0000${identity?.source ?? ''}\u0000${identity?.refOrKey ?? ''}`;
        if (seenIdentity.has(methodless))
            continue;
        seenIdentity.add(methodless);
        hits.push(row);
    }
    return hits;
}
//# sourceMappingURL=login.js.map