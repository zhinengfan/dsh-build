import { pickerObservation, pickerProjections } from './helpers/resume-picker.js';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, symlinkSync, renameSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Context, Logger } from '@deepseek-ai/cordis';
import { SessionId } from '@deepseek-ai/dsh-session';
import { SessionAlreadyOwnedError } from '@deepseek-ai/dsh-session-persistence';
import type { AgentHandle, AgentRegistry } from '@deepseek-ai/dsh-agent';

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
  // 每次提交都要拿到对应条目的 revision。
  let hostRevision: number | undefined = 4;
  const ctx = {
    settings: {
      describe: (options: unknown) => {
        assert.deepEqual(options, { redactSecrets: true });
        return hostRevision === undefined ? [] : [{ ns: 'dsh-build', revision: hostRevision }];
      },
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
  hostRevision = undefined;
  await assert.rejects(layer.update({ sessionStartup: 'claim' }), /revision is unavailable/);
  assert.equal(updates.length, 1);
});

function claimHarness(change?: 'revision' | 'archive' | 'owner' | 'cwd' | 'turn' | 'unknown'
    | 'next-step' | 'next-turn' | 'checkpoint' | 'restore-failed' | 'binding' | 'unavailable' | 'late'
    | 'claimed' | 'incomplete' | 'open' | 'busy' | 'preset' | 'archive-after-setup' | 'flat-rewind'
    | 'shell' | 'migration' | 'unbound' | 'no-registry' | 'unverified' | (() => void),
    draft: { cwd?: string; acquire?: () => Promise<void>; registry?: object } = {}) {
  const calls: string[] = [];
  const leases: string[] = [];
  const cwd = draft.cwd ?? '/repo';
  const draftHeader = {
    version: 3,
    id: 'session-draft',
    ...(change === 'flat-rewind' ? { origin: 'rewind' } : {}),
    createdAt: 1000,
    isSeeded: false,
    cwd,
  };
  const log = change === 'shell' ? [{
    seq: 0, type: 'agent/inbox/spliced', data: { target: 'next-turn', start: 0, inserted: [{
      id: 'shell', role: 'user', source: { kind: 'dsh-build' }, meta: {
        'dsh-build/shell': { version: 1, command: 'pwd', cwd, executionId: 'done', submissionId: 's', state: 'success' },
      },
    }] },
  }] : change === 'checkpoint'
    ? [{ seq: 0, type: 'plugin:dsh-build/pending-shell', ignorable: true, data: ['pending'] }]
    : change === 'claimed'
      ? [{ seq: 0, type: 'agent/inbox/spliced', data: { removedCount: 1, inserted: [] } }]
      : [];
  const session = {
    id: draftHeader.id,
    header: change === 'cwd' ? { ...draftHeader, cwd: '/other' } : draftHeader,
    inheritedEventCount: 0, seq: log.length + Number(change === 'incomplete'),
    readEvents: async () => log,
    readonlyView: () => session,
  };
  const agent = {
    session, id: session.id, ctx: { on() {} },
    inbox: { nextStep: change === 'next-step' ? [{}] : [], nextTurn: change === 'next-turn' ? [{}] : [] },
  };
  const handle = { agent } as unknown as AgentHandle;
  let prepared = false;
  const ctx = {
    get(name: string): unknown {
      if (name === 'agentPresets') return {
        defaultId: 'ptc',
        presetForSession: () => change === 'preset' ? 'chat' : null,
        async mount(_ctx: Context, id: string) {
          if (id === 'chat') throw new Error('Unknown agent preset: chat');
          assert.equal(id, 'ptc');
        },
      };
      if (name === 'agents') {
        return {
          turnBoundaryOf: () => ({ openTurnStartSeq: change === 'open' ? 0 : null, lastTurn: 0, lastStepBoundary: null }),
          resume: async (options: Parameters<AgentRegistry['resume']>[0]) => {
            assert.equal(options.resumeSessionId, draftHeader.id);
            assert.ok(options.signal && options.setup);
            if (change === 'busy') throw new SessionAlreadyOwnedError(SessionId(draftHeader.id));
            await draft.acquire?.();
            leases.push('open');
            try {
              if (change === 'restore-failed') throw new Error('restore failed');
              const commit = await options.setup(handle.agent.ctx, handle.agent);
              prepared = true;
              if (typeof change === 'function') change();
              if (change === 'late') session.seq++;
              assert.ok(commit);
              commit.commit();
              calls.push(`resume:${options.resumeSessionId}`);
              return handle;
            } catch (error) {
              leases.push('close');
              throw error;
            }
          },
          create: async ({ sessionId, meta }: { sessionId: string; meta: { cwd: string } }) => {
            calls.push(`create:${sessionId}`);
            assert.equal(meta.cwd, cwd);
            return {
              agent: { id: sessionId, session: { id: sessionId, header: { id: sessionId, cwd: meta.cwd } } },
              dispose: async () => { calls.push('dispose'); },
            } as unknown as AgentHandle;
          },
        };
      }
      if (name === 'sessions') {
        return { get: () => !leases.length ? undefined : change === 'owner' ? {} : session, list: () => [] };
      }
      if (name === 'sessionPersistence') {
        const record = { header: draftHeader, revision: 'r', sizeBytes: 3,
          ...(change === 'migration' ? { formatStatus: 'migration-required' } : {}) };
        const listed = change === 'flat-rewind' ? { ...draftHeader, revision: 'r', sizeBytes: 3 } : record;
        return { list: async () => [listed], stat: async () => change === 'revision' ? { ...record, revision: 'new' } : record };
      }
      if (name === 'workspaceRegistry') {
        if (change === 'no-registry') return;
        if (draft.registry) return draft.registry;
        return {
          get archivedSessionIds() {
            return (change === 'archive' && leases.length) || (change === 'archive-after-setup' && prepared)
              ? [draftHeader.id] : [];
          },
          resolveBySession() {
            if (change === 'unbound') return;
            if (change === 'unverified') throw new Error('unverified');
            if (change === 'unavailable' && prepared) throw new Error('registry unavailable');
            return { id: change === 'binding' && prepared ? 'other' : 'initial' };
          },
        };
      }
      if (name === 'sessionProjections') return pickerProjections;
      if (name === 'sessionData') return { open: () => assert.fail('write lease belongs to agents.resume') };
      if (name === 'sessionQuery') {
        return {
          getListMetadata: () => ({ blank: change === 'unknown' ? undefined : change !== 'turn' }),
          observeSession: async () => pickerObservation([{ type: 'permission/preset', seq: 0, time: 1000 }], true),
        };
      }
      return undefined;
    },
  } as unknown as Context;
  return { ctx, calls, handle, cwd, leases };
}

test('claimOrCreateAgent：扁平记录中带 origin 的草稿不会取得写租约', async () => {
  const { ctx, calls, cwd, leases } = claimHarness('flat-rewind');
  await claimOrCreateAgent(ctx, config, stateStub(), loggerStub().logger, cwd, 'claim');
  assert.deepEqual(leases, []);
  assert.equal(calls.length, 1);
  assert.match(calls[0]!, /^create:/);
});

test('claimOrCreateAgent：claim 认领最久未用的空草稿（不新建）', async () => {
  const { ctx, calls, handle, cwd } = claimHarness();
  const { logger } = loggerStub();
  const created = await claimOrCreateAgent(ctx, config, stateStub(), logger, cwd, 'claim');
  assert.equal(created, handle, '返回被认领草稿的 handle');
  assert.deepEqual(calls, ['resume:session-draft'], '用同一份带租约的数据恢复，零新建');
});

for (const change of ['revision', 'archive', 'owner', 'cwd', 'turn', 'unknown', 'next-step', 'next-turn',
  'checkpoint', 'restore-failed', 'binding', 'unavailable', 'late', 'claimed', 'incomplete', 'open', 'preset', 'archive-after-setup', 'shell'] as const) {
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

test('two windows see the same draft and only the host lease winner can commit it', async () => {
  let attempts = 0;
  let release!: () => void;
  const both = new Promise<void>(resolve => { release = resolve; });
  const acquire = async () => {
    if (++attempts === 1) return both;
    release();
    throw new SessionAlreadyOwnedError(SessionId('session-draft'));
  };
  const windows = [claimHarness(undefined, { acquire }), claimHarness(undefined, { acquire })];
  const opened = await Promise.all(windows.map(w => claimOrCreateAgent(
    w.ctx, config, stateStub(), loggerStub().logger, w.cwd, 'claim',
  )));
  assert.equal(attempts, 2);
  assert.equal(opened.filter(h => h.agent.id === 'session-draft').length, 1);
  assert.equal(windows.flatMap(w => w.calls).filter(c => c.startsWith('create:')).length, 1);
  assert.deepEqual(windows.flatMap(w => w.leases), ['open']);
});

for (const change of ['unbound', 'no-registry', 'unverified', 'migration'] as const) {
  test(`automatic claim without a workspace target handles ${change} before the lease`, async () => {
    const h = claimHarness(change);
    await claimOrCreateAgent(h.ctx, config, stateStub(), loggerStub().logger, h.cwd, 'claim');
    assert.equal(h.calls.length, 1);
    if (change === 'unbound') assert.deepEqual(h.calls, ['resume:session-draft']);
    else {
      assert.match(h.calls[0]!, /^create:/);
      assert.deepEqual(h.leases, []);
    }
  });
}

for (const match of [false, true]) {
  test(`a startup workspace requires its direct ID even with identical names and directories (match=${match})`, async () => {
    const cwd = process.cwd();
    const attached: string[] = [];
    const target = {
      id: 'selected', title: 'same', defaultEnvironmentId: 'e',
      sessionIds: match ? ['session-draft'] : [] as string[],
      async attachSession(id: string) { attached.push(id); this.sessionIds.push(id); },
    };
    const other = { ...target, id: 'other', sessionIds: match ? [] : ['session-draft'] };
    const registry = {
      get: (key: string) => key === target.id ? target : other,
      environments: { get: () => ({ id: 'e', updatedAt: 'now', resources: [{ kind: 'dir', path: cwd }] }), setResources() {} },
      archivedSessionIds: [],
      resolveBySession: (id: string) => [other, target].find(w => w.sessionIds.includes(id)),
    };
    const h = claimHarness(undefined, { registry, cwd });
    const opened = await claimOrCreateAgent(h.ctx, { ...config, workspaceId: target.id }, stateStub(),
      loggerStub().logger, '/unrelated', 'claim');
    assert.equal(registry.resolveBySession(opened.agent.id), target);
    assert.equal(registry.resolveBySession('session-draft'), match ? target : other);
    assert.deepEqual(h.leases, match ? ['open'] : []);
    assert.deepEqual(attached, match ? [] : [opened.agent.id]);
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
  const { ctx, cwd, calls } = claimHarness('busy');
  const { logger, warnings } = loggerStub();
  await claimOrCreateAgent(ctx, config, stateStub(), logger, cwd, 'claim');
  assert.match(calls[0]!, /^create:session-/);
  assert.deepEqual(warnings, []);
});

test('a setup failure keeps the actual error distinct from a busy writer', async () => {
  const { ctx, cwd } = claimHarness('preset');
  const { logger, warnings } = loggerStub();
  await claimOrCreateAgent(ctx, config, stateStub(), logger, cwd, 'claim');
  assert.match(warnings.join(' '), /Unknown agent preset: chat/);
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
