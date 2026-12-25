/**
 * dsh-build — language 设置项的规范定义（schema / scopes / i18n 共用）。
 *
 * `language` 是 `dsh-build` namespace 的顶层键：`system`（出厂默认，跟随
 * 系统语言）/ `zh` / `en`。`system` 不落盘具体 locale —— 实际 locale 由
 * 环境推断（LC_ALL > LANG，`zh*` → zh，其他 → en；与 Rust
 * `i18n::locale_from_env` 同语义），并经 `status_snapshot.values.locale`
 * 推给 Rust（单一事实源仍是本设置项）。
 */

/** language 设置项的合法值。 */
export type LanguageSetting = 'system' | 'zh' | 'en';

/** 设置单选集合（顺序即展示/循环顺序）。 */
export const LANGUAGE_OPTIONS: readonly LanguageSetting[] = ['system', 'zh', 'en'];

/** 环境推断（纯函数，可测）：LC_ALL 优先于 LANG；`zh*` → zh，其他 → en。 */
export function resolveLocaleFromEnv(
  lang: string | undefined,
  lcAll: string | undefined,
): 'zh' | 'en' {
  const probe = [lcAll, lang].find((value) => value !== undefined && value.trim().length > 0);
  return probe !== undefined && probe.trim().toLowerCase().startsWith('zh') ? 'zh' : 'en';
}

/** language 设置项 → locale（`system` 走进程 env 推断）。 */
export function localeForSetting(setting: LanguageSetting): 'zh' | 'en' {
  if (setting !== 'system') return setting;
  return resolveLocaleFromEnv(process.env.LANG, process.env.LC_ALL);
}
