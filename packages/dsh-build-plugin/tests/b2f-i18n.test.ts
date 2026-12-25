/**
 * TS 侧 i18n —— language 设置解析、locale 环境推断、
 * status_snapshot.locale 推送、命令文案双语切换（含 Grok 锚与插值）。
 */
import assert from 'node:assert/strict';
import { describe, it } from 'node:test';

import {
  LANGUAGE_OPTIONS,
  localeForSetting,
  resolveLocaleFromEnv,
} from '../src/config/language.js';
import type { LanguageSetting } from '../src/config/language.js';
import { normalizeLanguageSection, normalizeSettingsScope } from '../src/config/schema.js';
import {
  SCOPE_IDS,
  buildDisplayPickerPayload,
  buildSettingsPickerPayload,
  resolveLanguageEffective,
} from '../src/config/scopes.js';
import { setUiLocale, uiLocale, t } from '../src/i18n.js';
import { RuntimeSnapshotBuilder } from '../src/runtime/snapshot.js';
import type { GitInfoSnapshot } from '../src/runtime/git-info.js';
import type { PresentationEvent } from '../src/types.js';
import { permissionApplyHintText } from '../src/commands.js';

describe('b2f language resolution', () => {
  it('resolveLocaleFromEnv follows zh* and prefers LC_ALL', () => {
    assert.equal(resolveLocaleFromEnv('zh_CN.UTF-8', undefined), 'zh');
    assert.equal(resolveLocaleFromEnv('ZH_TW', ''), 'zh');
    assert.equal(resolveLocaleFromEnv('en_US.UTF-8', 'zh_CN'), 'zh');
    assert.equal(resolveLocaleFromEnv('zh_CN', 'en_US.UTF-8'), 'en');
    assert.equal(resolveLocaleFromEnv('ja_JP.UTF-8', undefined), 'en');
    assert.equal(resolveLocaleFromEnv(undefined, undefined), 'en');
    assert.equal(resolveLocaleFromEnv('  ', ''), 'en');
  });

  it('localeForSetting resolves system via env and passes through explicit values', () => {
    assert.equal(localeForSetting('zh'), 'zh');
    assert.equal(localeForSetting('en'), 'en');
    // system 分支与进程 env 相关，但结果必为合法 locale。
    assert.ok(['zh', 'en'].includes(localeForSetting('system')));
  });

  it('resolveLanguageEffective layers user < project < session over system default', () => {
    assert.equal(resolveLanguageEffective([]), 'system');
    assert.equal(resolveLanguageEffective([{ language: 'zh' }, null, {}]), 'zh');
    assert.equal(
      resolveLanguageEffective([{ language: 'zh' }, { language: 'en' }, undefined]),
      'en',
    );
    assert.equal(
      resolveLanguageEffective([
        { language: 'en' },
        null,
        { language: 'zh' },
      ]),
      'zh',
    );
  });

  it('normalizeLanguageSection accepts legal values and ignores noise', () => {
    assert.deepEqual(normalizeLanguageSection('zh'), { language: 'zh' });
    assert.deepEqual(normalizeLanguageSection('system'), { language: 'system' });
    assert.deepEqual(normalizeLanguageSection('fr'), {});
    assert.deepEqual(normalizeLanguageSection(42), {});
    assert.deepEqual(normalizeSettingsScope({ language: 'en' }).languagePatch, {
      language: 'en',
    });
    assert.deepEqual(normalizeSettingsScope({ language: 'klingon' }).languagePatch, {});
  });

  it('LANGUAGE_OPTIONS is the stable selection set', () => {
    assert.deepEqual([...LANGUAGE_OPTIONS], ['system', 'zh', 'en']);
  });
});

describe('b2f ts locale strings', () => {
  it('t() switches surfaces between zh baseline and en', () => {
    setUiLocale('zh');
    assert.equal(t('cmd.rewind.desc'), '在指定 turn 边界创建子分支并原地进入（rewind picker）');
    assert.equal(t('cmd.thinking.desc'), '切换思考内容默认展开或收起（用户全局）');
    assert.equal(t('cmd.thinking.state.collapsed'), '收起');
    setUiLocale('en');
    assert.equal(t('cmd.jump.usage'), 'Usage: /jump (no turn number)');
    assert.equal(t('cmd.timeline.desc'), 'Show/hide turn navigation ticks');
    assert.equal(t('cmd.thinking.desc'), 'Set thinking expansion (user-level, persists across sessions; on expand / off collapse)');
    assert.equal(t('cmd.thinking.state.expanded'), 'expanded');
    assert.equal(t('cmd.thinking.refresh_failed'), 'The thinking setting was saved, but the UI could not be refreshed');
    setUiLocale('zh');
    assert.equal(t('cmd.jump.usage'), '用法：/jump（不接受回合号）');
    assert.equal(t('cmd.timeline.desc'), '显示／隐藏回合导航刻度');
    assert.equal(t('cmd.thinking.refresh_failed'), '思考设置已保存，但界面刷新失败');
    // 缺键回退：zh 态回键名。
    assert.equal(t('no.such.key'), 'no.such.key');
    assert.equal(uiLocale(), 'zh');
  });

  it('permissionApplyHintText is locale-aware (zh label/value, en official name)', () => {
    setUiLocale('zh');
    assert.equal(
      permissionApplyHintText('workspace-write'),
      '已切换到 工作区读写（workspace-write）',
    );
    assert.equal(permissionApplyHintText('mystery'), '已切换到 mystery');
    assert.equal(
      permissionApplyHintText('danger-full-access', 'danger-full-access'),
      '已切换到 完全访问（danger-full-access）',
    );
    setUiLocale('en');
    assert.equal(permissionApplyHintText('workspace-write'), 'Switched to Workspace write');
    assert.equal(
      permissionApplyHintText('danger-full-access', 'danger-full-access'),
      'Switched to Danger full access',
    );
    setUiLocale('zh');
  });
});

describe('b2f snapshot locale push', () => {
  const session = () => null;
  const deps = (locale: () => 'zh' | 'en') => ({
    session,
    currentSelection: () => null,
    permission: () => null,
    sessionName: () => null,
    projections: null,
    jobs: null,
    git: {
      get(_cwd: string | undefined): Promise<GitInfoSnapshot | null> {
        return Promise.resolve(null);
      },
    },
    canPush: () => true,
    locale,
  });

  it('status_snapshot carries values.locale and pushes on switch (single source)', async () => {
    let current: 'zh' | 'en' = 'zh';
    const pushed: PresentationEvent[] = [];
    const builder = new RuntimeSnapshotBuilder(deps(() => current), (event) => {
      pushed.push(event);
    });
    await builder.refresh();
    let snapshot = pushed.find((event) => event.kind === 'status_snapshot');
    assert.ok(snapshot !== undefined, 'snapshot pushed');
    assert.equal(
      (snapshot.payload as { values: { locale?: string } }).values.locale,
      'zh',
    );
    const afterFirst = pushed.length;
    // 同值去重：不重复推送。
    await builder.refresh();
    assert.equal(pushed.length, afterFirst);
    // 切换 → 新快照携带新 locale。
    current = 'en';
    await builder.refresh();
    assert.equal(pushed.length, afterFirst + 1);
    snapshot = pushed[pushed.length - 1];
    assert.ok(snapshot !== undefined);
    assert.equal(
      (snapshot.payload as { values: { locale?: string } }).values.locale,
      'en',
    );
  });
});

describe('b2f language row (moved to /settings in S2)', () => {
  it('display_picker no longer carries the language row; settings_picker does', () => {
    const effective = { preset: 'default' as const, items: {} as Record<string, boolean> };
    const display = buildDisplayPickerPayload(effective, SCOPE_IDS);
    // 负向契约：语言行已迁入 /settings。
    assert.equal('language' in display.current, false);
    assert.equal('languages' in display, false);
    const settings = buildSettingsPickerPayload({
      values: { language: 'en', startupMode: 'fullscreen', sessionStartup: 'claim', jobOutputThrottle: '1s' },
      scope: 'user',
      revision: 1,
    });
    const language = settings.fields.find((field) => field.id === 'language');
    assert.equal(language?.value, 'en');
    assert.deepEqual(language?.options?.map((option) => option.id), ['system', 'zh', 'en']);
  });

  it('language setting roundtrip through normalizeSettingsScope (configStore chain)', () => {
    const scope = normalizeSettingsScope({ language: 'zh' });
    const effective = resolveLanguageEffective([scope.languagePatch]);
    assert.equal<string>(effective, 'zh' satisfies LanguageSetting);
  });
});
