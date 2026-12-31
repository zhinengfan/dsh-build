import { t, uiLocale } from '../i18n.js';
export const SIDE_OPERATIONS = ['close', 'new'];
export const OVERLAY_TAKES_OVER_INPUT_COMMANDS = [
    'diff',
    'resume',
    'workspace',
    // `/sessions` 与 `/resume` 同一个 handler（同一 picker 寿命），
    // 因此同样接管输入。
    'sessions',
    'new',
    'clear',
    'rewind',
    'undo',
    'jump',
    'model',
    'aux-model',
    'preset',
    'effort',
    'settings',
    'config',
    'preferences',
    'prefs',
    'display',
    'statusline',
    'status',
    'usage',
    'login',
    'logout',
];
/**
 * JSON-safe command descriptor for the Rust menu (names never hardcoded).
 * `submitBare` is retained as presentation metadata; Enter routing does not
 * consult it. `requiresInput` declares that a bare command needs input.
 * `takesOverInput` declares the post-Enter input ownership transfer.
 */
export function commandToDto(cmd) {
    const dto = {
        name: cmd.name,
        description: cmd.description,
    };
    if (cmd.input !== undefined && typeof cmd.input.hint === 'string') {
        dto.input = { hint: cmd.input.hint };
    }
    if (cmd.submitBare === true) {
        dto.submitBare = true;
    }
    if (cmd.requiresInput === true)
        dto.requiresInput = true;
    if (cmd.takesOverInput === true) {
        dto.takesOverInput = true;
    }
    return dto;
}
export function commandOutcome(execution) {
    if (execution === undefined)
        return { kind: 'unknown' };
    if (typeof execution !== 'object' || execution === null || !('result' in execution)) {
        throw new Error('Command result unavailable');
    }
    const result = execution.result;
    if (typeof result !== 'object' || result === null || !('kind' in result)
        || (result.kind !== 'success' && result.kind !== 'error')) {
        throw new Error('Command result unavailable');
    }
    return {
        kind: 'executed',
        ...('text' in result && typeof result.text === 'string' ? { text: result.text } : {}),
        outcome: result.kind,
    };
}
/**
 * 官方权限预设值 → 双语显示名。zh 态取本地中文
 * 映射（permission-presets 官方包未提供中文资源）；en 态取官方英文名
 * （AGENTS.md Grok-first）。未命中的预设回退官方 value（不编造）。官方英文原文保留在官方命令
 * 的 与细节回显里，这里只包装提示条主文案（不改任何写入语义）。
 */
const PERMISSION_PRESET_LABEL_KEYS = {
    'read-only': 'perm.label.read_only',
    'workspace-write': 'perm.label.workspace_write',
    'danger-full-access': 'perm.label.danger_full_access',
    custom: 'perm.label.custom',
    // `auto` 独立文案 —— 语义是宿主 autoAdmit 集成（experimental
    // per-call），绝不呈现为「始终批准」。官方 optionOf('auto').name 落回
    // 裸键名（spec 无 name），不补键则 zh 态原样漏出英文。
    auto: 'perm.label.auto',
};
/**
 * 预设显示名 —— 环/`/permission` 下拉/常驻徽标三处统一的
 * 唯一映射点。zh 态走本地键表（permission-presets 官方包未提供中文资源）；
 * en 态官方名优先（DSH 数据不译），官方名缺失或就是裸键名（`auto` 的官方
 * 形状）时回退本地 en 列，再回退原始键。永不编造。locale 即当前 UI locale
 * （快照 lane 的 `deps.locale` 同为 `uiLocale()` —— 单一事实源），徽标值与
 * values.locale 同帧折出。
 */
export function permissionPresetDisplayName(value, officialName) {
    const key = PERMISSION_PRESET_LABEL_KEYS[value];
    if (key !== undefined) {
        if (uiLocale() === 'zh')
            return t(key);
        if (officialName.length > 0 && officialName !== value)
            return officialName;
        return t(key);
    }
    return officialName.length > 0 ? officialName : value;
}
/**
 * 权限应用回执文案：与选择器共用同一个显示名来源。
 * - 已知预设：zh 走本地中文名；en 有效官方名优先，缺失/裸键名回退本地 en 列。
 * - 未映射预设：有官方名时显示原名+原值，否则仅显示原值，不编造译名。
 */
export function permissionApplyHintText(value, officialName = '') {
    const label = permissionPresetDisplayName(value, officialName);
    if (label !== value) {
        return t('perm.applied.labeled', { label, value });
    }
    return t('perm.applied.plain', { value });
}
//# sourceMappingURL=catalog.js.map