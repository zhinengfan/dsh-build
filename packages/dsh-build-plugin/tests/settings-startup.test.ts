import { pickerObservation, pickerProjections } from './helpers/resume-picker.js';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, symlinkSync, renameSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';

import {
  claimOrCreateAgent,
  planStartupSession,
  resolveStartupSessionAtBoot,
  resolveStartupSessionSetting,
} from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { UserSettingsLayer } from '../src/config/user-settings.js';
import {
  buildDisplayPickerPayload,
  buildSettingsPickerPayload,
} from '../src/config/scopes.js';
import { resolveDisplayEffective } from '../src/config/display-catalog.js';
import type { PluginConfig } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

function loggerStub(): { logger: Logger; warnings: string[] } {
  const warnings: string[] = [];
  const logger = {
    info: () => {},
    debug: () => {},
    warn: (line: string) => warnings.push(line),
    error: () => {},
  } as unknown as Logger;
  return { logger, warnings };
}

/** Host-shaped volatile reference (`Volatile<T>`：稳定引用，`.get()` 现读）。 */
function volatileRef<T>(value: T): { get(): T } {
  return { get: () => value };
}

/**
 * The resolved-plugin-config stand-in for the boot resolver: `sessionStartup`
 * is a volatile ref whose value is what a real profile (composition base +
 * user patch) resolved to.
 */
function configWithStartup(value: unknown): PluginConfig {
  return { sessionStartup: volatileRef(value) } as unknown as PluginConfig;
}

function stateStub(): RuntimeState {
  return {
    disposed: false,
    modelSelectionRef: { current: { provider: 'p', model: 'm' }, assembled: undefined },
  } as unknown as RuntimeState;
}

const config = { batchDelayMs: 1 } as unknown as PluginConfig;

test('planStartupSession：显式 --resume 优先于设置；否则 claim/new 各自成计划', () => {
  assert.deepEqual(
    planStartupSession({ resumeSessionId: 'session-x', sessionStartup: 'new' }),
    { kind: 'resume', sessionId: 'session-x' },
    '显式意图不被设置覆盖',
  );
  assert.deepEqual(planStartupSession({ sessionStartup: 'claim' }), { kind: 'claim' });
  assert.deepEqual(planStartupSession({ sessionStartup: 'new' }), { kind: 'create' });
  assert.deepEqual(
    planStartupSession({ resumeSessionId: '', sessionStartup: 'claim' }),
    { kind: 'claim' },
    '空 id 不算显式恢复',
  );
});

test('resolveStartupSessionSetting：defaults < base < user < project，非法值忽略', () => {
  assert.equal(resolveStartupSessionSetting({}), 'claim', '出厂默认 = 认领');
  assert.equal(resolveStartupSessionSetting({ base: 'new' }), 'new');
  assert.equal(resolveStartupSessionSetting({ base: 'new', user: 'claim' }), 'claim', 'user 覆盖 base');
  assert.equal(
    resolveStartupSessionSetting({ base: 'new', user: 'claim', project: 'new' }),
    'new',
    'project 覆盖 user',
  );
  assert.equal(resolveStartupSessionSetting({ base: 'bogus', user: 42, project: null }), 'claim');
  assert.equal(resolveStartupSessionSetting({ user: 'claim' }), 'claim');
});

test('resolveStartupSessionSetting：user 层既认 namespace 对象也认裸值（R1-01 回归）', () => {
  // 0.1.7-rc.2 生产调用方把 **整个 resolved settings 对象** 喂给 user 层
  // （`liveSettingsOf(config)`）；只喂裸值的实现会把它静默丢弃。
  assert.equal(
    resolveStartupSessionSetting({ user: { sessionStartup: 'new' } }),
    'new',
    '整个 namespace 对象形态必须生效',
  );
  assert.equal(
    resolveStartupSessionSetting({ user: { sessionStartup: 'claim', language: 'zh' } }),
    'claim',
    '对象里其他键不干扰取值',
  );
  assert.equal(
    resolveStartupSessionSetting({ user: { language: 'zh' } }),
    'claim',
    'namespace 里没有该键 → 该层为空',
  );
  assert.equal(resolveStartupSessionSetting({ user: ['new'] }), 'claim', '数组不是层');
  assert.equal(
    resolveStartupSessionSetting({ base: 'new', user: { sessionStartup: 'claim' } }),
    'claim',
    'user（对象）覆盖 base',
  );
  assert.equal(
    resolveStartupSessionSetting({ user: { sessionStartup: 'new' }, project: 'claim' }),
    'claim',
    'project 仍覆盖 user（对象形态不破坏链序）',
  );
  assert.equal(resolveStartupSessionSetting({ user: 'new' }), 'new', '裸值形态继续可用');
});

test('resolveStartupSessionAtBoot：resolved volatile 配置真正决定启动行为（R1-01 端到端）', () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-build-startup-user-'));
  try {
    // 宿主解析后的插件配置（composition base + user profile patch 已合并）：
    // 用户已把 sessionStartup 设为 new —— 无需注册步骤、无需 agent 即可读。
    const { logger } = loggerStub();
    assert.equal(
      resolveStartupSessionAtBoot(configWithStartup('new'), dir, logger),
      'new',
      'resolved user 层在没有项目文件时必须赢过默认 claim',
    );
    assert.equal(
      resolveStartupSessionAtBoot(configWithStartup(undefined), dir, logger),
      'claim',
      'volatile 值缺省 → 该层为空，回落默认',
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('resolveStartupSessionAtBoot：user 层来自 resolved 配置，project 层来自 cwd 文件', () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-build-startup-'));
  try {
    const { logger } = loggerStub();
    assert.equal(
      resolveStartupSessionAtBoot(configWithStartup(undefined), dir, logger),
      'claim',
      '两层都没有 → 默认',
    );

    mkdirSync(join(dir, '.dsh-build'), { recursive: true });
    writeFileSync(
      join(dir, '.dsh-build', 'settings.yaml'),
      'dsh-build-workspace:\n  sessionStartup: new\n',
      'utf8',
    );
    assert.equal(
      resolveStartupSessionAtBoot(configWithStartup(undefined), dir, logger),
      'new',
      'project 层生效（无需任何 agent）',
    );

    assert.equal(
      resolveStartupSessionAtBoot(configWithStartup('claim'), dir, logger),
      'new',
      'project 覆盖 user',
    );
    const file = join(dir, '.dsh-build', 'settings.yaml');
    const outside = join(dir, 'outside.yaml');
    renameSync(file, outside);
    symlinkSync(outside, file);
    assert.equal(resolveStartupSessionAtBoot(configWithStartup('claim'), dir, logger), 'claim');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('UserSettingsLayer：读走 volatile ref 现读，写走 ctx.settings.update(dsh-build, expectedRevision)', async () => {
  const updates: Array<{ ns: string; patch: object; expectedRevision?: number }> = [];
  // （②）：describe 现读条目 revision 作 expectedRevision 传入
  // （宿主邀请的守卫面）；条目缺失时 update 不带 expected。
  let hostRevision = 4;
  const ctx = {
    settings: {
      describe: () => [{ ns: 'dsh-build', revision: hostRevision }],
      update: async (ns: string, patch: object, expectedRevision?: number) => {
        updates.push({ ns, patch, expectedRevision });
      },
    },
  } as unknown as Context;
  let live = 'claim';
  const layer = new UserSettingsLayer(ctx, {
    sessionStartup: { get: () => live },
    thinkingCollapsed: { get: () => true },
  } as unknown as PluginConfig);

  assert.deepEqual(
    layer.get(),
    {
      showTool: undefined,
      showThinking: undefined,
      thinkingCollapsed: true,
      showTurn: undefined,
      showStep: undefined,
      showTimeline: undefined,
      display: undefined,
      status: undefined,
      language: undefined,
      startupMode: undefined,
      sessionStartup: 'claim',
      jobOutputThrottle: undefined,
    },
    'get() 返回 volatile ref 的现读值',
  );
  live = 'new';
  assert.equal(layer.get().sessionStartup, 'new', 'ref 值更新后 get() 立即可见（无需重建）');

  await layer.update({ sessionStartup: 'new' });
  assert.deepEqual(
    updates,
    [{ ns: 'dsh-build', patch: { sessionStartup: 'new' }, expectedRevision: 4 }],
    'update() 寻址 dsh-build profile 条目并携带 describe 的 revision（M4-②）',
  );
});

function claimHarness(change?: 'revision' | 'archive' | 'owner' | 'cwd' | 'turn' | 'unknown'
    | 'next-step' | 'next-turn' | 'checkpoint' | 'restore-failed' | (() => void)) {
  const calls: string[] = [];
  const leases: string[] = [];
  const cwd = '/repo';
  const draftHeader = {
    version: 3,
    id: 'session-draft',
    createdAt: 1000,
    isSeeded: false,
    cwd,
  };
  const handle = { agent: { id: 'agent-draft' } } as unknown as AgentHandle;
  const ctx = {
    get(name: string): unknown {
      if (name === 'agents') {
        return {
          createFromData: async (data: { header: { id: string }; close(): Promise<void> }, options: { mode: string }) => {
            if (change === 'restore-failed') {
              await data.close();
              throw new Error('restore failed');
            }
            calls.push(`${options.mode}:${data.header.id}`);
            return handle;
          },
          create: async (options: { sessionId: string }) => {
            calls.push(`create:${options.sessionId}`);
            return { agent: { id: 'agent-new' } } as unknown as AgentHandle;
          },
        };
      }
      if (name === 'sessions') {
        return { get: () => change === 'owner' && leases.length ? {} : undefined, list: () => [] };
      }
      if (name === 'sessionPersistence') {
        const record = { header: draftHeader, revision: 'r', sizeBytes: 3 };
        return { list: async () => [record], stat: async () => change === 'revision' ? { ...record, revision: 'new' } : record };
      }
      if (name === 'workspaceRegistry') {
        return { archivedSessionIds: change === 'archive' && leases.length ? [draftHeader.id] : [] };
      }
      if (name === 'sessionProjections') return pickerProjections;
      if (name === 'sessionData') return {
        open: async () => {
          leases.push('open');
          return {
            header: change === 'cwd' ? { ...draftHeader, cwd: '/other' } : draftHeader,
            blank: change === 'unknown' ? undefined : change !== 'turn',
            inheritedEventCount: 0,
            nextStep: change === 'next-step' ? [{}] : [],
            nextTurn: change === 'next-turn' ? [{}] : [],
            readEvents: async () => {
              if (typeof change === 'function') change();
              return change === 'checkpoint'
                ? [{ type: 'plugin:dsh-build/pending-shell', ignorable: true, data: ['pending'] }]
                : [];
            },
            close: async () => { leases.push('close'); },
          };
        },
      };
      if (name === 'sessionQuery') {
        return {
          observeSession: async () => pickerObservation([{ type: 'permission/preset', seq: 0, time: 1000 }], true),
        };
      }
      return undefined;
    },
  } as unknown as Context;
  return { ctx, calls, handle, cwd, leases };
}

test('claimOrCreateAgent：claim 认领最久未用的空草稿（不新建）', async () => {
  const { ctx, calls, handle, cwd } = claimHarness();
  const { logger } = loggerStub();
  const created = await claimOrCreateAgent(ctx, config, stateStub(), logger, cwd, 'claim');
  assert.equal(created, handle, '返回被认领草稿的 handle');
  assert.deepEqual(calls, ['restore:session-draft'], '用同一份带租约的数据恢复，零新建');
});

for (const change of ['revision', 'archive', 'owner', 'cwd', 'turn', 'unknown', 'next-step', 'next-turn',
  'checkpoint', 'restore-failed'] as const) {
  test(`claimOrCreateAgent：候选在接手时发生变化（${change}），释放租约并且只新建一次`, async () => {
    const { ctx, calls, cwd, leases } = claimHarness(change);
    const state = stateStub();
    await claimOrCreateAgent(ctx, config, state, loggerStub().logger, cwd, 'claim');
    assert.deepEqual(leases, change === 'revision' ? [] : ['open', 'close']);
    assert.equal(calls.length, 1);
    assert.match(calls[0]!, /^create:session-/);
    assert.equal(state.claimController, undefined);
  });
}

test('claimOrCreateAgent：持有写租约时取消，只关闭数据，不恢复也不新建', async () => {
  const state = stateStub();
  const { ctx, calls, cwd, leases } = claimHarness(() => state.claimController?.abort());
  await assert.rejects(claimOrCreateAgent(ctx, config, state, loggerStub().logger, cwd, 'claim'), { name: 'AbortError' });
  assert.deepEqual(leases, ['open', 'close']);
  assert.deepEqual(calls, []);
  assert.equal(state.claimController, undefined);
});

test('claimOrCreateAgent：设置成 new 时即使有草稿也新建（用户显式选择）', async () => {
  const { ctx, calls, cwd } = claimHarness();
  const { logger } = loggerStub();
  await claimOrCreateAgent(ctx, config, stateStub(), logger, cwd, 'new');
  assert.equal(calls.length, 1);
  assert.match(calls[0]!, /^create:session-/, 'new = 每次启动新建');
});

test('claimOrCreateAgent：草稿被占用 → 新建（认领不阻塞启动）', async () => {
  const { ctx, cwd } = claimHarness();
  const busy = {
    get(name: string): unknown {
      if (name === 'sessionData') {
        return { open: async () => { throw new Error('SessionAlreadyOwnedError'); } };
      }
      return (ctx as unknown as { get(n: string): unknown }).get(name);
    },
  } as unknown as Context;
  const { logger, warnings } = loggerStub();
  const handle = await claimOrCreateAgent(busy, config, stateStub(), logger, cwd, 'claim');
  assert.equal((handle.agent as { id: string }).id, 'agent-new', '全部候选不可用 → 新建，UI 照常起来');
  assert.ok(
    warnings.some((line) => line.includes('SessionAlreadyOwnedError')),
    '失败原因进日志（可归因）',
  );
});

// 先把该设置落在现有设置面（`/display` 的枚举行）， 随 language /
// startupMode 一起迁入 `/settings` 浮层；这里只固定 的载荷与三层写入。

test('会话启动行已从 display_picker 迁入 settings_picker（S2 负向契约）', () => {
  const effective = { preset: 'default' as const, items: resolveDisplayEffective([]).items };
  const display = buildDisplayPickerPayload(effective, ['user', 'project']);
  assert.equal('sessionStartup' in display.current, false, '/display 不再携带该行');
  assert.equal('sessionStartups' in display, false);
  assert.equal('language' in display.current, false, '语言行同样已迁出');
  const settings = buildSettingsPickerPayload({
    values: { language: 'system', startupMode: 'fullscreen', sessionStartup: 'claim', jobOutputThrottle: '1s' },
    scope: 'project',
    revision: 4,
  });
  assert.deepEqual(settings.scope, 'project');
  assert.equal(settings.revision, 4);
  const row = settings.fields.find((field) => field.id === 'sessionStartup');
  assert.equal(row?.value, 'claim');
  assert.deepEqual(row?.options?.map((option) => option.id), ['claim', 'new']);
  assert.deepEqual(settings.fields.map((field) => field.id), [
    'language',
    'theme',
    'startupMode',
    'sessionStartup',
    'jobOutputThrottle',
  ], '字段顺序 = 展示顺序');
});
