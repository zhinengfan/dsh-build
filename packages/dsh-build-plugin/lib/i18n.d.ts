/**
 * TS 侧轻量 i18n（与 Rust `src/i18n.rs` 同约定）。
 *
 * - **单一事实源**：language 设置项（`dsh-build` namespace 的
 *   `language: system|zh|en`，configStore 三层持久化）。TS 解析 effective
 *   值后：①把 locale 写进本模块（命令文案即时切换）；②经
 *   `status_snapshot.values.locale` 推给 Rust —— Rust 不落盘、不第二存储。
 * - **跟随系统**：设置值 `system`（出厂默认）按环境推断（LC_ALL > LANG，
 *   `zh*` → zh，其他 → en）——与 Rust `locale_from_env` 同语义，同一进程
 *   同一 env，两端在首次推送前即一致。
 * - **英文基准（AGENTS.md Grok-first）**：Grok 有英文原文的键照抄原串；本表只收 TS 拥有
 *   的文案（slash 命令描述/hint/反馈、picker 提示、配置反馈）；键名与
 *   Rust 表一样跨批稳定（4 新增文案沿用）。
 */
import { localeForSetting, resolveLocaleFromEnv } from './config/language.js';
import type { LanguageSetting } from './config/language.js';
/** 界面 locale（实际渲染语言）。 */
export type UiLocale = 'zh' | 'en';
export { localeForSetting, resolveLocaleFromEnv };
export type { LanguageSetting };
export declare function inWindowLocale<T>(window: {
    sideParent?: unknown;
    languageEffective: LanguageSetting | null;
}, run: () => T): T;
/** 当前 TS 侧 locale（命令文案与 status_snapshot.locale 的取值处）。 */
export declare function uiLocale(): UiLocale;
/** 切换 TS 侧 locale（调用方负责随后刷新命令 registry 与快照推送）。 */
export declare function setUiLocale(locale: UiLocale): void;
/** language 设置项 → 显示名（双语）。 */
export declare function languageOptionLabel(setting: LanguageSetting): string;
type Params = Record<string, string | number>;
/** scope id → 显示名（反馈文案用）。 */
export declare function scopeLabel(scope: 'session' | 'project' | 'user'): string;
/** 查表 + 插值：`t('cmd.timeline.desc')`。缺键回退 zh，再缺回退键名。 */
export declare function t(key: string, params?: Params, locale?: UiLocale): string;
