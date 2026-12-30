import { DEFAULT_THEME, THEME_OPTIONS } from "./theme.js";
/**
 * dsh-build — Phase 2 三层 scope 存储与 picker payload 构造。
 *
 * 三层 scope（显示名：当前会话 / 项目 / 用户）：
 * - `session`：仅内存（随会话结束自然消失）；
 * - `project`：读写 `<session cwd>/.dsh-build/settings.yaml` 的
 *   `dsh-build-workspace:` 段（read-modify-write 保留其他内容）；
 * - `user`：DSH 官方 `ctx.settings` 的 `dsh-build` namespace
 *   （`scope.update(patch)`，只覆盖声明字段）。
 *
 * effective 解析 precedence：schema defaults < composition base < user <
 * project < session（resolveDisplayEffective / resolveStatusEffective）。
 * Phase 2 只做显式保存；覆盖删除与「恢复采用上层设置」延后到统一 Settings
 * 命令面板。
 *
 * picker payload 构造器生成 `display_picker` / `status_picker` 控制事件载荷
 * （catalog + current + scopes， 契约）。载荷类型必须用 type alias 以便
 * 直接赋给 `PresentationEvent.payload: JsonValue`。
 */
import { DISPLAY_CATALOG_GROUPS, resolveDisplayEffective, displayPresetItems, } from './display-catalog.js';
import { STATUS_CATALOG_GROUPS, resolveStatusEffective } from './status-catalog.js';
import { normalizeSettingsScope } from './schema.js';
import { isDeepStrictEqual } from 'node:util';
import { normalizeLanguageSection } from './schema.js';
import { scopeLabel, languageOptionLabel, t, uiLocale } from '../i18n.js';
import { LANGUAGE_OPTIONS } from './language.js';
import { loadWorkspaceLanguage, loadWorkspaceSettings, readWorkspaceSection, readWorkspaceSettings, workspaceSettingsPath } from './workspace.js';
import { normalizeJobOutputThrottleSection, normalizeStartupModeSection } from './schema.js';
import { normalizeSessionStartupSection } from './schema.js';
import { JOB_OUTPUT_THROTTLE_OPTIONS, STARTUP_MODE_OPTIONS } from './schema.js';
import { SESSION_STARTUP_OPTIONS } from './schema.js';
/** picker 的作用域单选集合（顺序即展示顺序）。 */
export const SCOPE_IDS = ['session', 'project', 'user'];
/** 作用域显示名（command_result 反馈文案用； 双语查表）。 */
export const SCOPE_LABELS = {
    get session() {
        return scopeLabel('session');
    },
    get project() {
        return scopeLabel('project');
    },
    get user() {
        return scopeLabel('user');
    },
};
/**
 * language 层解析 precedence：schema default（`system`）< user <
 * project < session。后层只覆盖声明字段。返回 effective language 设置值
 * （非 locale；`system` 的 locale 解析在 `localeForSetting`）。
 */
export function resolveLanguageEffective(layers) {
    let effective = 'system';
    for (const layer of layers) {
        if (layer?.language !== undefined)
            effective = layer.language;
    }
    return effective;
}
/** language 设置项的显示名（反馈文案用）。 */
export { languageOptionLabel as languageSettingLabel };
/**
 * 启动模式层解析 precedence：schema default（`fullscreen`）
 * < user < project < session。后层只覆盖声明字段。
 */
export function resolveStartupModeEffective(layers) {
    let effective = 'fullscreen';
    for (const layer of layers) {
        if (layer?.startupMode !== undefined)
            effective = layer.startupMode;
    }
    return effective;
}
/**
 * 会话启动行为解析 precedence：schema default（`claim`）< composition base <
 * user < project。**没有 session 层**——该设置决定的是「下一次启动怎么建
 * 会话」，而本进程的会话在解析时已经存在（（三））。
 */
export function resolveSessionStartupEffective(layers) {
    let effective = 'claim';
    for (const layer of layers) {
        if (layer?.sessionStartup !== undefined)
            effective = layer.sessionStartup;
    }
    return effective;
}
/**
 * Resolve the effective thinking default from one raw user read. An unreadable
 * read keeps `previous` (the last known value) instead of falling back to
 * `auto`; only a genuine absence means auto.
 */
export function resolveThinkingDefaultFromRead(read, previous) {
    if (read.status === 'set')
        return read.collapsed ? 'collapsed' : 'expanded';
    if (read.status === 'unset')
        return 'auto';
    return previous;
}
/**
 * Read the raw user-layer thinking value through a duck-typed settings scope.
 * `unreadable` covers a missing seam, a missing `dsh-build` descriptor
 * (schema/fiber unavailable) and a throwing `describe()`; callers must keep
 * the last committed value rather than treating it as `unset`/auto.
 */
export function readThinkingUser(scope) {
    if (scope === null || scope.readUserSection === undefined)
        return { status: 'unreadable' };
    try {
        const section = scope.readUserSection();
        if (section === undefined)
            return { status: 'unset' };
        const value = section['thinkingCollapsed'];
        return typeof value === 'boolean' ? { status: 'set', collapsed: value } : { status: 'unset' };
    }
    catch {
        return { status: 'unreadable' };
    }
}
const SESSION_SCALARS = ["language", "theme", "jobOutputThrottle", "showTimeline"];
function projectScalar(project, key) {
    return key === "showTimeline" ? project?.legacy?.showTimeline : project?.[key];
}
function normalizeUserSettings(value, raw) {
    const presentEnabled = !(value && typeof value === 'object' && 'presentEnabled' in value && value.presentEnabled === false);
    return { raw, resolved: normalizeSettingsScope(value), presentEnabled };
}
const throttleDelay = { off: Infinity, '1s': 1000, '3s': 3000, '10s': 10000 };
/**
 * 三层配置存储。session 层在内存；project 层读写 `.dsh-build/settings.yaml`；
 * user 层经宿主 settings 表单缝（可为 null —— 服务缺失时该层为空）。
 */
export class ConfigStore {
    userScope;
    cwd;
    sessionDisplay = {};
    sessionStatus = {};
    sessionScalars = {};
    displayPresetOrigin;
    displayItemOrigins = new Map();
    statusItemOrigins = new Map();
    adopted = null;
    observedUserThrottle;
    get current() {
        return this.adopted;
    }
    observeSessionTheme(cwd, current) {
        let theme = current();
        if (theme === undefined) {
            const settings = new ConfigStore(this.userScope, () => cwd);
            settings.adoptLatest({ allowBootFallback: true });
            theme = settings.current?.theme;
        }
        return () => {
            theme = current() ?? theme;
            return theme;
        };
    }
    readSavedUserSettings() {
        const snapshot = this.userScope?.commitSnapshot?.();
        const raw = snapshot ? snapshot.section ?? {} : this.userScope?.readUserSection?.();
        const value = snapshot?.base === undefined ? this.userScope?.get() : { ...snapshot.base, ...raw };
        return normalizeUserSettings(value, raw);
    }
    readProjectSection() {
        const cwd = this.cwd();
        return cwd ? readWorkspaceSection(workspaceSettingsPath(cwd)) : undefined;
    }
    readSavedSettings() {
        const project = readWorkspaceSettings(this.cwd());
        return { user: this.readSavedUserSettings(), project };
    }
    adoptLatest({ allowBootFallback = false } = {}) {
        let saved;
        try {
            saved = this.readSavedSettings();
        }
        catch (error) {
            if (!allowBootFallback || this.adopted !== null)
                throw error;
            saved = {
                user: normalizeUserSettings(this.userScope?.get()),
                project: this.readProjectSettingsLayer(),
            };
        }
        return this.adoptSettings(saved);
    }
    adoptSettings({ user, project }) {
        this.reconcileScalarSettings(project, user.raw ?? {});
        const display = { user: user.resolved.displayPatch, project: project?.display ?? null };
        const status = { user: user.resolved.statusPatch, project: project?.status ?? null };
        const preset = this.displayPresetOrigin;
        if (preset && !isDeepStrictEqual(preset.saved, display[preset.scope])) {
            delete this.sessionDisplay.preset;
            this.displayPresetOrigin = undefined;
        }
        for (const [id, scope] of this.displayItemOrigins) {
            if (display[scope]?.overrides?.[id] !== this.sessionDisplay.overrides?.[id]) {
                delete this.sessionDisplay.overrides?.[id];
                this.displayItemOrigins.delete(id);
            }
        }
        for (const [id, scope] of this.statusItemOrigins) {
            if (status[scope]?.items?.[id] !== this.sessionStatus.items?.[id]) {
                delete this.sessionStatus.items?.[id];
                this.statusItemOrigins.delete(id);
            }
        }
        const sourceFor = (key, userValue) => {
            const scope = this.sessionScalars[key]?.scope;
            if (scope !== undefined)
                return scope === 'session' ? scope : undefined;
            if (project?.[key] !== undefined)
                return 'project';
            if (userValue !== undefined)
                return 'user';
            return user.raw === undefined ? undefined : 'default';
        };
        const resolved = user.resolved;
        const explicit = normalizeSettingsScope(user.raw);
        const language = project?.language ?? resolved.languagePatch.language ?? 'system';
        const userThrottle = resolved.jobOutputThrottlePatch.jobOutputThrottle ?? '1s';
        const next = {
            display: resolveDisplayEffective([display.user, display.project ?? {}, this.sessionDisplay]),
            status: resolveStatusEffective([status.user, status.project ?? {}, this.sessionStatus]),
            language: this.sessionScalars.language?.value ?? language,
            theme: this.sessionScalars.theme?.value ?? project?.theme ?? resolved.theme ?? DEFAULT_THEME,
            jobOutputThrottle: this.sessionScalars.jobOutputThrottle?.value ?? project?.jobOutputThrottle ?? userThrottle,
            showTimeline: this.sessionScalars.showTimeline?.value ?? project?.legacy?.showTimeline
                ?? resolved.legacyVisibilityPatch.showTimeline ?? false,
            presentEnabled: user.presentEnabled,
            sources: {
                language: sourceFor('language', explicit.languagePatch.language),
                theme: sourceFor("theme", explicit.theme),
                jobOutputThrottle: sourceFor('jobOutputThrottle', explicit.jobOutputThrottlePatch.jobOutputThrottle),
                presentEnabled: user.raw === undefined ? undefined : typeof user.raw.presentEnabled === 'boolean' ? 'user' : 'default',
            },
        };
        this.observedUserThrottle = userThrottle;
        const { sources: _sources, ...previous } = this.adopted ?? next;
        const { sources: _nextSources, ...nextValues } = next;
        const changed = !isDeepStrictEqual(previous, nextValues);
        this.adopted = next;
        return changed;
    }
    observeNoiseReduction() {
        const current = this.adopted;
        if (current === null)
            return false;
        const user = this.readSavedUserSettings();
        const latest = user.resolved.jobOutputThrottlePatch.jobOutputThrottle ?? '1s';
        const previous = this.observedUserThrottle;
        this.observedUserThrottle = latest;
        if (previous === undefined || throttleDelay[latest] <= throttleDelay[previous]
            || throttleDelay[latest] <= throttleDelay[current.jobOutputThrottle]
            || this.sessionScalars.jobOutputThrottle?.scope === 'session')
            return false;
        // A removed project value no longer blocks the exception. A failed read
        // must leave the current value intact, so use the strict reader here.
        if (readWorkspaceSettings(this.cwd())?.jobOutputThrottle !== undefined)
            return false;
        delete this.sessionScalars.jobOutputThrottle;
        current.jobOutputThrottle = latest;
        current.sources.jobOutputThrottle = normalizeJobOutputThrottleSection(user.raw?.jobOutputThrottle).jobOutputThrottle === undefined ? 'default' : 'user';
        return true;
    }
    constructor(userScope, cwd) {
        this.userScope = userScope;
        this.cwd = cwd;
    }
    /** Session-list preferences have only the existing user layer, no overlay/cache. */
    readSessionList() {
        return this.userScope?.readSessionList?.();
    }
    readSessionListEntry(sessionId) {
        return this.userScope?.readSessionListEntry?.(sessionId);
    }
    writeSessionOpened(sessionId, at) {
        return this.userScope?.writeSessionOpened?.(sessionId, at) ?? Promise.resolve(false);
    }
    writeSessionSeenBatch(seen) {
        return this.userScope?.writeSessionSeenBatch?.(seen) ?? Promise.resolve(false);
    }
    writeSessionSeen(sessionId, seq) {
        return this.userScope?.writeSessionSeen?.(sessionId, seq) ?? Promise.resolve(false);
    }
    writeSessionForkSource(source) {
        return this.userScope?.writeSessionForkSource?.(source) ?? Promise.resolve(false);
    }
    /** cleanup: only the user layer holds these entries; absent seam = no-op. */
    pruneSessionList(options) {
        return this.userScope?.pruneSessionList?.(options) ?? Promise.resolve([]);
    }
    /** user 层 display（从 scope 解析值实时读取；legacy flat 键已并入）。 */
    displayUser() {
        return normalizeSettingsScope(this.userScope?.get()).displayPatch;
    }
    /** user 层 status。 */
    statusUser() {
        return normalizeSettingsScope(this.userScope?.get()).statusPatch;
    }
    /** project 层 display（文件缺失/坏文件时为 null，层为空）。 */
    displayProject() {
        return loadWorkspaceSettings(this.cwd())?.display ?? null;
    }
    /** project 层 status。 */
    statusProject() {
        return loadWorkspaceSettings(this.cwd())?.status ?? null;
    }
    /** session 层 display（内存）。 */
    displaySession() {
        return this.sessionDisplay;
    }
    /** session 层 status（内存）。 */
    statusSession() {
        return this.sessionStatus;
    }
    explicitSessionAppearance() {
        const overrides = Object.fromEntries(Object.entries(this.sessionDisplay.overrides ?? {})
            .filter(([id]) => !this.displayItemOrigins.has(id)));
        const items = Object.fromEntries(Object.entries(this.sessionStatus.items ?? {})
            .filter(([id]) => !this.statusItemOrigins.has(id)));
        return {
            display: {
                ...(this.displayPresetOrigin === undefined && this.sessionDisplay.preset !== undefined
                    && { preset: this.sessionDisplay.preset }),
                ...(Object.keys(overrides).length > 0 && { overrides }),
            },
            status: Object.keys(items).length > 0 ? { items } : {},
        };
    }
    /** user 层 language（从 scope 解析值实时读取）。 */
    languageUser() {
        const value = this.userScope?.get()?.language;
        return normalizeLanguageSection(value);
    }
    /** project 层 language（文件缺失/坏文件时为 null，层为空）。 */
    languageProject() {
        const value = loadWorkspaceLanguage(this.cwd());
        return value === null ? null : { language: value };
    }
    /** session 层 language（内存）。 */
    languageSession() {
        return normalizeLanguageSection(this.sessionScalars.language?.value);
    }
    explicitSessionScalars() {
        return {
            ...(this.sessionScalars.theme?.scope === "session" && { theme: this.sessionScalars.theme.value }),
            ...(this.sessionScalars.language?.scope === "session" && { language: this.sessionScalars.language.value }),
            ...(this.sessionScalars.jobOutputThrottle?.scope === "session" && { jobOutputThrottle: this.sessionScalars.jobOutputThrottle.value }),
        };
    }
    /** user 层 startupMode（从 scope 解析值实时读取）。 */
    startupModeUser() {
        return normalizeStartupModeSection(this.userScope?.get()?.startupMode);
    }
    /** project 层 startupMode（文件缺失/坏文件时层为空）。 */
    startupModeProject() {
        const value = loadWorkspaceSettings(this.cwd())?.startupMode;
        return value === undefined ? null : { startupMode: value };
    }
    /** 会话启动行为 user 层（从 scope 解析值实时读取）。 */
    sessionStartupUser() {
        return normalizeSessionStartupSection(this.userScope?.get()?.sessionStartup);
    }
    /** 会话启动行为 project 层（文件缺失/坏文件时层为空）。 */
    sessionStartupProject() {
        const value = loadWorkspaceSettings(this.cwd())?.sessionStartup;
        return value === undefined ? null : { sessionStartup: value };
    }
    /** user 层 jobOutputThrottle（volatile ref 现读）。 */
    jobOutputThrottleUser() {
        return normalizeJobOutputThrottleSection(this.userScope?.get()?.jobOutputThrottle);
    }
    /** project 层 jobOutputThrottle（文件缺失/坏文件时层为空）。 */
    jobOutputThrottleProject() {
        const value = loadWorkspaceSettings(this.cwd())?.jobOutputThrottle;
        return value === undefined ? null : { jobOutputThrottle: value };
    }
    /** session 层 flat visibility（目前只有 `showTimeline`；thinking 不再有会话层）。 */
    visibilitySession() {
        const setting = this.sessionScalars.showTimeline;
        return setting === undefined ? {} : { showTimeline: setting.value };
    }
    /**
     * 用户级 thinking 默认态：只读 raw user section。`set` = 用户显式值
     * （`true` = 收起 / `false` = 展开）；`unset` = 无持久用户值（`auto`，保持
     * 既有产品行为）；`unreadable` = 宿主读面失败，调用方必须保留已有状态，
     * **不得**把它当作 `auto`。不读 project/session 旧覆盖，也不把 schema
     * default 当作用户值。
     */
    thinkingUserRead() {
        return readThinkingUser(this.userScope);
    }
    get userSettings() {
        return this.userScope;
    }
    projectSettingsPath() {
        return workspaceSettingsPath(this.cwd());
    }
    readUserSettingsLayer() {
        try {
            return this.userScope?.readUserSection === undefined
                ? undefined : this.userScope.readUserSection() ?? {};
        }
        catch {
            return undefined;
        }
    }
    readProjectSettingsLayer() {
        return loadWorkspaceSettings(this.cwd());
    }
    reconcileScalarSettings(project, user = this.readUserSettingsLayer()) {
        for (const key of SESSION_SCALARS) {
            const setting = this.sessionScalars[key];
            if (!setting || setting.scope === "session" || (setting.scope === "user" && user === undefined))
                continue;
            const saved = setting.scope === "user" ? user?.[key] : projectScalar(project, key);
            if (saved !== setting.value)
                delete this.sessionScalars[key];
        }
    }
    resolvedUserSettings() {
        try {
            return this.readSavedUserSettings().resolved;
        }
        catch {
            return normalizeSettingsScope(this.userScope?.get());
        }
    }
    applyScalarSettings(patch, scope) {
        const user = scope === 'session' ? undefined : this.resolvedUserSettings();
        const project = scope === 'session' ? null : this.readProjectSettingsLayer();
        const inherited = {
            language: project?.language ?? user?.languagePatch.language ?? 'system',
            theme: project?.theme ?? user?.theme ?? DEFAULT_THEME,
            jobOutputThrottle: project?.jobOutputThrottle ?? user?.jobOutputThrottlePatch.jobOutputThrottle ?? '1s',
            showTimeline: project?.legacy?.showTimeline ?? user?.legacyVisibilityPatch.showTimeline ?? false,
        };
        const apply = (key, setting) => {
            if (setting === undefined)
                return;
            if (scope !== 'session' && setting.value === inherited[key])
                delete this.sessionScalars[key];
            else
                this.sessionScalars[key] = setting;
        };
        if (patch.theme !== undefined) {
            apply("theme", { value: patch.theme, scope });
            if (this.adopted) {
                this.adopted.theme = patch.theme;
                this.adopted.sources.theme = scope === "session" || !this.sessionScalars.theme ? scope : undefined;
            }
        }
        if (patch.language !== undefined) {
            apply('language', { value: patch.language, scope });
            if (this.adopted) {
                this.adopted.language = patch.language;
                this.adopted.sources.language = scope === 'session' || !this.sessionScalars.language ? scope : undefined;
            }
        }
        if (patch.jobOutputThrottle !== undefined) {
            apply('jobOutputThrottle', { value: patch.jobOutputThrottle, scope });
            if (scope === 'user')
                this.observedUserThrottle = patch.jobOutputThrottle;
            if (this.adopted) {
                this.adopted.jobOutputThrottle = patch.jobOutputThrottle;
                this.adopted.sources.jobOutputThrottle = scope === 'session' || !this.sessionScalars.jobOutputThrottle ? scope : undefined;
            }
        }
        if (patch.showTimeline !== undefined) {
            apply('showTimeline', { value: patch.showTimeline, scope });
            if (this.adopted)
                this.adopted.showTimeline = patch.showTimeline;
        }
        if (patch.presentEnabled !== undefined && this.adopted) {
            this.adopted.presentEnabled = patch.presentEnabled;
            this.adopted.sources.presentEnabled = 'user';
        }
    }
    applyDisplaySettings(layer, target, preserve) {
        const inherit = target !== 'session';
        const user = inherit ? this.resolvedUserSettings().displayPatch : {};
        const project = inherit ? this.displayProject() : null;
        if (layer.preset !== undefined) {
            const keep = Object.fromEntries(Object.entries(this.sessionDisplay.overrides ?? {})
                .filter(([id]) => preserve(id)));
            const inherited = resolveDisplayEffective([user, project ?? {}]);
            const chosen = displayPresetItems(layer.preset);
            const matches = inherit && isDeepStrictEqual(inherited, { preset: layer.preset, items: chosen });
            this.sessionDisplay = { ...(matches ? {} : { preset: layer.preset }), overrides: keep };
            this.displayPresetOrigin = !matches && target !== 'session'
                ? { scope: target, saved: target === 'user' ? user : project } : undefined;
            for (const id of this.displayItemOrigins.keys()) {
                if (!preserve(id))
                    this.displayItemOrigins.delete(id);
            }
            if (this.adopted) {
                this.adopted.display = resolveDisplayEffective([{ preset: layer.preset, overrides: keep }]);
            }
            return;
        }
        const overrides = { ...this.sessionDisplay.overrides };
        const inherited = resolveDisplayEffective([user, project ?? {}, { ...this.sessionDisplay, overrides: undefined }]);
        for (const [id, value] of Object.entries(layer.overrides ?? {})) {
            const item = id;
            this.displayItemOrigins.delete(item);
            if (inherit && inherited.items[item] === value)
                delete overrides[item];
            else {
                overrides[item] = value;
                if (target !== 'session')
                    this.displayItemOrigins.set(item, target);
            }
        }
        this.sessionDisplay = { ...this.sessionDisplay, overrides };
        if (this.adopted) {
            this.adopted.display = {
                preset: 'custom',
                items: { ...this.adopted.display.items, ...layer.overrides },
            };
        }
    }
    applyStatusSettings(layer, target) {
        const items = { ...this.sessionStatus.items };
        const inherited = target === 'session' ? null
            : resolveStatusEffective([this.resolvedUserSettings().statusPatch, this.statusProject() ?? {}]);
        for (const [id, value] of Object.entries(layer.items ?? {})) {
            const item = id;
            this.statusItemOrigins.delete(item);
            if (inherited?.[item] === value)
                delete items[item];
            else {
                items[item] = value;
                if (target !== 'session')
                    this.statusItemOrigins.set(item, target);
            }
        }
        this.sessionStatus = { items };
        if (this.adopted)
            this.adopted.status = { ...this.adopted.status, ...layer.items };
    }
}
const DISPLAY_PICKER_PRESET_IDS = [
    'default',
    'verbose',
    'debug',
    'custom',
];
/** 构造 `display_picker` 载荷（current 取 effective 显示配置；字段位与 Rust
 * `ConfigPicker::from_payload` 读取的键对齐）。 */
export function buildDisplayPickerPayload(effective, scopes) {
    return {
        catalog: {
            groups: DISPLAY_CATALOG_GROUPS.map((group) => ({
                id: group.id,
                label: uiLocale() === 'en' ? group.labelEn : group.label,
                items: group.items.filter(item => !item.locked).map((item) => ({
                    id: item.id,
                    label: uiLocale() === 'en' ? item.labelEn : item.label,
                    locked: item.locked ?? false,
                })),
            })),
        },
        current: {
            preset: effective.preset,
            items: effective.items,
        },
        scopes: [...(scopes ?? SCOPE_IDS)],
        presets: DISPLAY_PICKER_PRESET_IDS.map((id) => ({
            id,
            items: displayPresetItems(id),
        })),
    };
}
/** 构造 `settings_picker` 载荷。`values` 由调用方按 effective 值给出
 * （本函数不做层解析，只组装呈现面）。 */
export function settingsLabels(key) {
    return { zh: t(key, undefined, "zh"), en: t(key, undefined, "en") };
}
function settingsOption(id, key) {
    return { id, label: t(key), labels: settingsLabels(key) };
}
export function buildSettingsPickerPayload(options) {
    const payload = {
        fields: [
            {
                id: 'language',
                label: t('settings.field.language'),
                kind: 'enum',
                value: options.values.language,
                options: LANGUAGE_OPTIONS.map((value) => settingsOption(value, 'lang.opt.' + value)),
            },
            {
                id: "theme",
                label: t("settings.field.theme"),
                kind: "enum",
                value: options.values.theme ?? DEFAULT_THEME,
                options: THEME_OPTIONS.map(value => settingsOption(value, `theme.label.${value}`)),
            },
            {
                id: 'startupMode',
                label: t('settings.field.startupMode'),
                kind: 'enum',
                value: options.values.startupMode,
                options: STARTUP_MODE_OPTIONS.map((value) => settingsOption(value, `startup.label.${value}`)),
            },
            {
                id: 'sessionStartup',
                label: t('settings.field.sessionStartup'),
                kind: 'enum',
                value: options.values.sessionStartup,
                options: SESSION_STARTUP_OPTIONS.map((value) => settingsOption(value, `sessionStartup.label.${value}`)),
            },
            {
                id: 'jobOutputThrottle',
                label: t('settings.field.jobOutputThrottle'),
                kind: 'enum',
                value: options.values.jobOutputThrottle,
                options: JOB_OUTPUT_THROTTLE_OPTIONS.map((value) => settingsOption(value, `jobOutputThrottle.label.${value}`)),
            },
        ],
        scopes: [...(options.scopes ?? SCOPE_IDS)],
        scope: options.scope,
        revision: options.revision,
    };
    if (options.values.presentEnabled !== undefined) {
        payload.fields.push({
            id: 'presentEnabled',
            label: t('settings.field.presentEnabled'),
            kind: 'bool',
            value: options.values.presentEnabled,
            saveScope: 'user',
        });
    }
    for (const field of payload.fields) {
        if (field.id === "presetDefault" || field.id === "model")
            continue;
        field.labels = settingsLabels(`settings.field.${field.id}`);
        const source = options.sources?.[field.id];
        if (source !== undefined)
            field.source = source;
        const values = options.scopeValues?.[field.id];
        if (values !== undefined)
            field.scopeValues = values;
    }
    if (options.notice !== undefined)
        payload.notice = options.notice;
    return payload;
}
/** 构造 `status_picker` 载荷（current 取 effective 状态行条目）。 */
export function buildStatusPickerPayload(items, scopes) {
    return {
        catalog: {
            groups: STATUS_CATALOG_GROUPS.map((group) => ({
                id: group.id,
                label: uiLocale() === 'en' ? group.labelEn : group.label,
                items: group.items.map((item) => ({ id: item.id, label: uiLocale() === 'en' ? item.labelEn : item.label })),
            })),
        },
        current: { items },
        scopes: [...(scopes ?? SCOPE_IDS)],
    };
}
//# sourceMappingURL=scopes.js.map