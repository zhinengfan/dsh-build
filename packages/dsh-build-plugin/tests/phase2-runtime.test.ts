/**
 * Phase 2 runtime 快照 lane 测试（`status_snapshot` 控制事件生产者）。
 *
 * 覆盖：git-info 异步缓存（真实临时仓库 + mock execFile：TTL 内复用、cwd
 * 变化失效、并发共享、失败静默返回 null）、RuntimeSnapshotBuilder 的
 * values/revision/asOfSeq、去重、turn elapsed 生命周期、canPush 门控与
 * 失败容错（git 失败、投影缺失/抛错、jobs 读不了、malformed event）、
 * 字段缺值不伪造。
 */
import { projectionRead } from './helpers/projections.js';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { GIT_CACHE_TTL_MS, GitInfoCache } from '../src/runtime/git-info.js';
import type { GitExec } from '../src/runtime/git-info.js';
import { RuntimeSnapshotBuilder } from '../src/runtime/snapshot.js';
import type {
  GitInfoCacheLike,
  JobsLike,
  ProjectionsLike,
  SessionEventLike,
  SessionLike,
  StatusSnapshotPayload,
} from '../src/runtime/snapshot.js';
import { RESYNC_CONTROL_SEQ } from '../src/types.js';
import type { PresentationEvent } from '../src/types.js';

/** 便捷 git 封装（测试内执行真实 git，stdio 静默）。 */
function git(cwd: string, args: readonly string[]): void {
  execFileSync('git', args as string[], { cwd, stdio: 'ignore' });
}

function tempDir(prefix: string): string {
  return mkdtempSync(join(tmpdir(), prefix));
}

function makeSession(overrides: Partial<{
  seq: number;
  header: Partial<{ id: string; cwd?: string }>;
  events: readonly SessionEventLike[];
}> = {}): SessionLike {
  const { events, ...rest } = overrides;
  return {
    seq: 5,
    header: { id: 'session-test', cwd: '/work' },
    snapshotEvents: () => events ?? [],
    ...rest,
  } as SessionLike;
}

/** 可变的 projection 快照 mock（测试中可改值再 refresh）。 */
function makeProjections(initial: Record<string, unknown>): {
  projections: ProjectionsLike;
  values: Record<string, unknown>;
} {
  const store: Record<string, unknown> = initial;
  return {
    projections: { getProjections: () => projectionRead(store) },
    values: store,
  };
}

/** builder 依赖形状（makeDeps 的返回 + 测试可覆盖字段）。 */
interface Deps {
  session: SessionLike;
  projections: ProjectionsLike;
  values: Record<string, unknown>;
  jobs: JobsLike;
  git: GitInfoCacheLike;
  caller: () => unknown;
  canPush: () => boolean;
  locale: () => 'zh' | 'en';
  otherSessions?: () => Promise<Array<{ sessionId: string; running?: boolean; waiting?: boolean }>>;
}

/** 完整的可用依赖（基础快照用例）。 */
function makeDeps(session: SessionLike, overrides: Partial<Deps> = {}): Deps {
  const projections = makeProjections({
    sessionStats: {
      turns: 3,
      steps: 9,
      llmMs: 1015000,
      toolMs: 283000,
      ttftMs: 7600,
      ttftSteps: 4,
      decodeMs: 20000,
      decodeTokens: 3000,
    },
    tokenUsage: {
      uncachedInputTokens: 100,
      outputTokens: 50,
      cacheReadTokens: 800,
      cacheWriteTokens: 50,
    },
    contextPressure: { projectedTokens: 281000, contextWindow: 1000000 },
    contextBreakdown: { systemTokens: 1200, toolsTokens: 800, messageTokens: 4000 },
  });
  return {
    session,
    projections: projections.projections,
    values: projections.values,
    jobs: { list: () => [{ status: 'running' }, { status: 'completed' }, { status: 'stopping' }] },
    git: { get: async () => ({ gitBranch: 'main', worktree: '/work', gitDirty: false }) },
    caller: () => ({ id: 'agent-test' }),
    canPush: () => true,
      locale: () => 'zh',
    ...overrides,
  };
}

/** 构造 builder 并收集推送事件（可选替换 onPush，用于注入推送失败）。 */
function makeBuilder(
  deps: Deps,
  onPush?: (event: PresentationEvent) => void,
): {
  builder: RuntimeSnapshotBuilder;
  pushed: PresentationEvent[];
} {
  const pushed: PresentationEvent[] = [];
  const builder = new RuntimeSnapshotBuilder(
    {
      session: () => deps.session,
      // currentSelection 替代旧 modelSelection（builder 合同升级）。
      currentSelection: () => ({ provider: 'deepseek-official', model: 'deepseek-v4-flash' }),
      permission: () => null,
      sessionName: () => null,
      projections: deps.projections,
      jobs: deps.jobs,
      git: deps.git,
      caller: deps.caller,
      canPush: deps.canPush,
      locale: deps.locale,
      ...(deps.otherSessions === undefined ? {} : { otherSessions: deps.otherSessions }),
    },
    (event) => {
      if (onPush === undefined) pushed.push(event);
      else onPush(event);
    },
  );
  // 真实 entry 在 enterChat 用已持有的重放数组种子 provenance；测试对齐。
  builder.seedUsageCacheProvenance(deps.session, deps.session.snapshotEvents());
  return { builder, pushed };
}

// GitInfoCache

test('git-info：真实仓库返回 branch/worktree/dirty，修改后 invalidate 重新读取', async () => {
  const dir = tempDir('dsh-build-git-');
  try {
    writeFileSync(join(dir, 'a.txt'), 'hello\n', 'utf8');
    git(dir, ['init']);
    git(dir, ['-c', 'user.name=t', '-c', 'user.email=t@t', 'add', '-A']);
    git(dir, ['-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-m', 'init']);

    const cache = new GitInfoCache();
    const info = await cache.get(dir);
    assert.ok(info !== null, 'init 后的仓库可读');
    assert.equal(info.gitDirty, false, '干净工作区');
    assert.equal(
      info.gitBranch,
      execFileSync('git', ['rev-parse', '--abbrev-ref', 'HEAD'], { cwd: dir }).toString().trim(),
      'branch 与 git 直读一致（不假设默认分支名）',
    );
    assert.equal(info.worktree, realpathSync(dir), 'worktree = 工作区根');

    // 修改文件 → 缓存仍新鲜（TTL 内不重新 spawn）→ invalidate 后为 dirty。
    writeFileSync(join(dir, 'a.txt'), 'changed\n', 'utf8');
    const stale = await cache.get(dir);
    assert.equal(stale?.gitDirty, false, '5s 缓存内保持旧值（不每帧执行 git）');
    cache.invalidate();
    const fresh = await cache.get(dir);
    assert.equal(fresh?.gitDirty, true, 'invalidate 后重新读取到 dirty');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('git-info：非 git 目录 / cwd 缺失返回 null，不抛错', async () => {
  const dir = tempDir('dsh-build-notgit-');
  try {
    const cache = new GitInfoCache();
    assert.equal(await cache.get(dir), null, '非 git 目录 → null');
    assert.equal(await cache.get(undefined), null, 'cwd 缺失 → null');
    assert.equal(await cache.get(''), null, '空 cwd → null');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('git-info：TTL 内同 cwd 复用、并发共享、cwd 变化失效（mock exec 计数）', async () => {
  assert.ok(GIT_CACHE_TTL_MS >= 5000, '缓存 TTL >= 5 秒');
  const calls: Array<{ args: string[]; cwd: string }> = [];
  const exec: GitExec = async (_file, args, options) => {
    calls.push({ args: [...args], cwd: options.cwd });
    if (args[0] === 'status') return { stdout: '', stderr: '' };
    if (args[0] === 'rev-parse' && args[1] === '--show-toplevel') return { stdout: `${options.cwd}\n`, stderr: '' };
    return { stdout: 'main\n', stderr: '' };
  };
  const cache = new GitInfoCache(exec);

  const first = await cache.get('/a');
  assert.ok(first !== null);
  assert.equal(calls.length, 3, '一次 fetch = 三个 git 命令');

  const second = await cache.get('/a');
  assert.equal(second, first, 'TTL 内同 cwd 直接复用快照引用');
  assert.equal(calls.length, 3, '缓存命中不重新 spawn');

  cache.invalidate();
  await cache.get('/a');
  assert.equal(calls.length, 6, 'invalidate 后重新执行');

  await cache.get('/b');
  assert.equal(calls.length, 9, 'cwd 变化重新执行');
  assert.deepEqual(calls[6]?.cwd, '/b');

  await cache.get('/a');
  assert.equal(calls.length, 12, '回到旧 cwd 也重新执行（缓存按 cwd 键控）');
});

test('git-info：并发同 cwd 只执行一次 fetch', async () => {
  const calls: string[][] = [];
  const exec: GitExec = async (_file, args) => {
    calls.push([...args]);
    return { stdout: 'main\n', stderr: '' };
  };
  const cache = new GitInfoCache(exec);
  const [a, b] = await Promise.all([cache.get('/a'), cache.get('/a')]);
  assert.deepEqual(a, b);
  assert.equal(calls.length, 3, '并发共享同一次 fetch');
});

test('git-info：任一命令失败整体返回 null（静默，不刷日志）', async () => {
  const boom = new GitInfoCache(async () => {
    throw new Error('git unavailable');
  });
  assert.equal(await boom.get('/x'), null, 'exec 拒绝 → null');

  const partial = new GitInfoCache(async (_file, args) => {
    if (args[0] === 'status') throw new Error('status failed');
    return { stdout: 'main\n', stderr: '' };
  });
  assert.equal(await partial.get('/x'), null, '任一命令失败 → 整体 null');
});

// RuntimeSnapshotBuilder

test('status_snapshot：完整依赖下 values/asOfSeq/revision 与信封形状', async () => {
  const session = makeSession({
    events: [{
      type: 'assistant/message',
      time: 1,
      data: {
        turn: 1,
        step: 1,
        stream: [],
        usage: { inputTokens: 100, outputTokens: 50, cacheReadTokens: 800, cacheWriteTokens: 50 },
      },
    }],
  });
  const deps = makeDeps(session);
  const { builder, pushed } = makeBuilder(deps);
  await builder.refresh();

  assert.equal(pushed.length, 1, '首次 refresh 必推');
  const event = pushed[0]!;
  assert.equal(event.kind, 'status_snapshot');
  assert.equal(event.seq, RESYNC_CONTROL_SEQ, '控制事件 seq = 0xffffffff');
  assert.equal(event.control, true, 'control 标记');

  const payload = event.payload as unknown as StatusSnapshotPayload;
  assert.equal(payload.revision, 1, '首个 revision = 1');
  assert.equal(payload.asOfSeq, 4, 'asOfSeq = session.seq - 1');

  const v = payload.values;
  assert.equal(v.sessionId, 'session-test');
  assert.equal(v.workdir, '/work');
  assert.equal(v.provider, 'deepseek-official');
  assert.equal(v.model, 'deepseek-v4-flash');
  assert.equal(v.gitBranch, 'main');
  assert.equal(v.worktree, '/work');
  assert.equal(v.gitDirty, false);
  assert.equal(v.turns, 3, 'sessionStats.turns');
  assert.equal(v.steps, 9, 'sessionStats.steps');
  assert.equal(v.llmTimeMs, 1015000, 'sessionStats.llmMs');
  assert.equal(v.toolTimeMs, 283000, 'sessionStats.toolMs');
  assert.equal(v.avgTTFT, 1900, 'ttftMs / ttftSteps = 7600 / 4');
  assert.equal(v.tokPerSec, 150, 'decodeTokens / decodeMs = 3000 / 20s');
  assert.equal(v.inputTokens, 100, 'input = uncachedInputTokens');
  assert.equal(v.outputTokens, 50);
  assert.equal(v.cacheReadTokens, 800, 'provider 上报了缓存字段 → 累计值可用');
  assert.equal(v.cacheWriteTokens, 50);
  assert.equal(v.cacheHitPct, 84, 'cacheRead / 输入侧 = 800 / (100 + 800 + 50)');
  assert.equal(v.contextUsed, 281000, 'contextPressure.projectedTokens');
  assert.equal(v.contextMax, 1000000, 'contextPressure.contextWindow');
  assert.equal(v.contextPct, 28, 'projected / window 四舍五入');
  assert.equal(v.contextSystemTokens, 1200, 'contextBreakdown.systemTokens');
  assert.equal(v.contextToolsTokens, 800, 'contextBreakdown.toolsTokens');
  assert.equal(v.contextMessageTokens, 4000, 'contextBreakdown.messageTokens');
  assert.equal(v.runningTasks, 2, '非终态 job 计数（running + stopping）');
});

test('status_snapshot：otherSessions 段（批 5 S5b）—— 有活性进 values、全空/缺 dep/读失败整段省略', async () => {
  const session = makeSession();

  // 有活性：进 values（呈现 DTO 数组，唯一计算第二消费者的载荷面）。
  const active = makeDeps(session, {
    otherSessions: async () => [
      { sessionId: 's-a', running: true },
      { sessionId: 's-b', waiting: true },
      { sessionId: 's-c' },
    ],
  });
  const activeBuilder = makeBuilder(active);
  await activeBuilder.builder.refresh();
  const payload = (activeBuilder.pushed[0]!.payload as unknown as StatusSnapshotPayload);
  assert.deepEqual(payload.values.otherSessions, [
    { sessionId: 's-a', running: true },
    { sessionId: 's-b', waiting: true },
    { sessionId: 's-c' },
  ]);

  // 全空布尔：整段省略（同 runningTasks 仅 >0 出现的口径，不给 Rust 造空段）。
  const idle = makeDeps(session, {
    otherSessions: async () => [{ sessionId: 's-a' }],
  });
  const idleBuilder = makeBuilder(idle);
  await idleBuilder.builder.refresh();
  const idlePayload = (idleBuilder.pushed[0]!.payload as unknown as StatusSnapshotPayload);
  assert.equal('otherSessions' in idlePayload.values, false, '无活性 → 段缺席');

  // dep 缺省（旧组合根/降级）：段缺席，不抛错。
  const bare = makeDeps(session);
  const bareBuilder = makeBuilder(bare);
  await bareBuilder.builder.refresh();
  const barePayload = (bareBuilder.pushed[0]!.payload as unknown as StatusSnapshotPayload);
  assert.equal('otherSessions' in barePayload.values, false, 'dep 缺省 → 段缺席');

  // 读失败：降级为缺席（不刷日志、不影响其余字段）。
  const failing = makeDeps(session, {
    otherSessions: async () => {
      throw new Error('live table gone');
    },
  });
  const failingBuilder = makeBuilder(failing);
  await failingBuilder.builder.refresh();
  assert.equal(failingBuilder.pushed.length, 1, '读失败不吞整帧');
  const failingPayload = (failingBuilder.pushed[0]!.payload as unknown as StatusSnapshotPayload);
  assert.equal('otherSessions' in failingPayload.values, false, '读失败 → 段缺席');
  assert.equal(failingPayload.values.runningTasks, 2, '其余字段照常');
});

test('status_snapshot：revision 单调且值不变不推（JSON 去重）', async () => {
  const session = makeSession();
  const deps = makeDeps(session);
  const { builder, pushed } = makeBuilder(deps);

  await builder.refresh();
  await builder.refresh();
  await builder.refresh();
  assert.equal(pushed.length, 1, '值不变重复 refresh 不推');

  // asOfSeq 变化（会话前进）→ 推 revision 2。
  session.seq = 6;
  await builder.refresh();
  assert.equal(pushed.length, 2);
  assert.equal((pushed[1]!.payload as unknown as StatusSnapshotPayload).revision, 2);
  assert.equal((pushed[1]!.payload as unknown as StatusSnapshotPayload).asOfSeq, 5);

  // 投影值变化 → 推 revision 3。
  deps.values.sessionStats = { turns: 4, steps: 10 };
  await builder.refresh();
  assert.equal(pushed.length, 3);
  const last = pushed[2]!.payload as unknown as StatusSnapshotPayload;
  assert.equal(last.revision, 3);
  assert.equal(last.values.turns, 4);
});

test('status_snapshot：并发 refresh 时后完成的旧 cut 不得覆盖新 cut', async () => {
  const session = makeSession();
  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  let othersCall = 0;
  let firstAtGate = false;
  const deps = makeDeps(session, {
    // 第一个 refresh 在读完旧投影值后停在这里；第二个 refresh 立刻完成。
    otherSessions: async () => {
      othersCall += 1;
      if (othersCall === 1) {
        firstAtGate = true;
        await gate;
      }
      return [];
    },
  });
  const { builder, pushed } = makeBuilder(deps);

  const older = builder.refresh();
  while (!firstAtGate) await Promise.resolve();
  // 新 cut 的投影值更新到 turns: 1，并且先完成、先推送。
  deps.values.sessionStats = { turns: 1, steps: 2 };
  const newer = builder.refresh();
  await newer;
  release();
  await older;

  assert.equal(pushed.length, 1, '只有新 cut 推送');
  const payload = pushed[0]!.payload as unknown as StatusSnapshotPayload;
  assert.equal(payload.revision, 1, '旧 cut 不得消耗 revision');
  assert.equal(payload.values.turns, 1, '状态行保留新 cut 的数值');
});

test('status_snapshot：推送失败不提交去重基线，下一次 refresh 重发', async () => {
  const session = makeSession();
  const deps = makeDeps(session);
  const pushed: PresentationEvent[] = [];
  let fail = true;
  const { builder } = makeBuilder(deps, (event) => {
    if (fail) {
      fail = false;
      throw new Error('transient push failure');
    }
    pushed.push(event);
  });

  await builder.refresh();
  assert.equal(pushed.length, 0, '失败的推送不落地');
  await builder.refresh();
  assert.equal(pushed.length, 1, '同值帧仍会在下一次 refresh 重发');
  const payload = pushed[0]!.payload as unknown as StatusSnapshotPayload;
  assert.equal(payload.revision, 1, '失败帧未消耗 revision');
  assert.equal(payload.values.turns, 3, '重发的是同一份合法 cut');
});

test('status_snapshot：turn elapsed 生命周期（turn/start 出现，turn/end 清空）', async () => {
  const session = makeSession();
  const deps = makeDeps(session);
  const { builder, pushed } = makeBuilder(deps);

  await builder.onEvent({ type: 'turn/start', time: Date.now() - 3000 });
  assert.equal(pushed.length, 1);
  const active = pushed[0]!.payload as unknown as StatusSnapshotPayload;
  assert.equal(typeof active.values.turnElapsedMs, 'number');
  assert.ok(
    active.values.turnElapsedMs! >= 2500 && active.values.turnElapsedMs! <= 4500,
    `约 3s（实际 ${active.values.turnElapsedMs}ms）`,
  );

  // turn/end 清空 elapsed（values 变化 → 推新 revision）。
  await builder.onEvent({ type: 'turn/end', time: Date.now() });
  assert.equal(pushed.length, 2);
  const settled = pushed[1]!.payload as unknown as StatusSnapshotPayload;
  assert.equal('turnElapsedMs' in settled.values, false, 'turn/end 后 elapsed 消失');
  assert.equal(settled.revision, 2);
});

test('status_snapshot：resetForBind 强制重发并在冷/热重绑恢复运行中回合', async () => {
  const session = makeSession();
  const deps = makeDeps(session);
  const { builder, pushed } = makeBuilder(deps);

  await builder.refresh();
  await builder.refresh();
  assert.equal(pushed.length, 1, '同值 refresh 仍去重');

  // A session_reset cleared Rust's snapshot; even an unchanged frame must send.
  builder.resetForBind([], 0);
  await builder.refresh();
  assert.equal(pushed.length, 2, 'rebind clears the dedupe and force-pushes');
  assert.equal(
    (pushed[1]!.payload as unknown as StatusSnapshotPayload).revision,
    2,
    'revision advances only on the real push',
  );

  // A turn started earlier in this process survives a rebind: elapsed is
  // anchored at the durable event time, not at the rebind instant.
  const startedAt = Date.now() - 30_000;
  builder.resetForBind([{ type: 'turn/start', seq: 1, time: startedAt }], 0);
  await builder.refresh();
  const resumed = pushed[2]!.payload as unknown as StatusSnapshotPayload;
  assert.ok(
    typeof resumed.values.turnElapsedMs === 'number'
      && resumed.values.turnElapsedMs >= 29_000
      && resumed.values.turnElapsedMs <= 32_000,
    `elapsed continues from the durable start (actual ${resumed.values.turnElapsedMs}ms)`,
  );

  // A cold-resume orphan (open turn below the process load watermark) is not
  // live work and must not fabricate a running elapsed.
  builder.resetForBind([{ type: 'turn/start', seq: 1, time: startedAt }], 2);
  await builder.refresh();
  const orphan = pushed[3]!.payload as unknown as StatusSnapshotPayload;
  assert.equal('turnElapsedMs' in orphan.values, false, 'cold orphan turn is not live');

  // A balanced replay (start + end) also clears it.
  builder.resetForBind([
    { type: 'turn/start', seq: 1, time: startedAt },
    { type: 'turn/end', seq: 2, time: startedAt + 1_000 },
  ], 0);
  await builder.refresh();
  const balanced = pushed[4]!.payload as unknown as StatusSnapshotPayload;
  assert.equal('turnElapsedMs' in balanced.values, false, 'turn/end closes the replay turn');
});

test('status_snapshot：invalidatePending 丢弃跨 bind 的在飞帧（旧会话不串新 generation）', async () => {
  const session = makeSession();
  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const deps = makeDeps(session, {
    git: {
      get: async () => {
        await gate;
        return { gitBranch: 'main', worktree: '/work', gitDirty: false };
      },
    },
  });
  const { builder, pushed } = makeBuilder(deps);

  const inFlight = builder.refresh();
  // The bind starts while the git-backed build is still awaiting.
  builder.invalidatePending();
  release();
  await inFlight;
  assert.equal(pushed.length, 0, 'half-built frame from the old binding is dropped');

  await builder.refresh();
  assert.equal(pushed.length, 1, 'the new binding pushes normally after invalidation');
});

test('one status read checks each unit at the same cut without retrying stale values', async () => {
  const deps = makeDeps(makeSession());
  const cut = projectionRead(deps.values, 9);
  const calls: string[][] = [];
  deps.projections = { getProjections: (session, keys) => {
    assert.equal(session, deps.session);
    calls.push([...keys]);
    return cut;
  } };
  const { builder, pushed } = makeBuilder(deps);
  const fields = () => (pushed.at(-1)!.payload as unknown as StatusSnapshotPayload).values;
  await builder.refresh();
  const keys = ['sessionStats', 'tokenUsage', 'contextPressure', 'contextBreakdown'];
  assert.deepEqual(calls, [keys]);
  assert.equal(fields().turns, 3);
  assert.equal(fields().contextUsed, 281000);
  assert.equal(fields().contextSystemTokens, 1200);
  assert.equal(fields().inputTokens, 100);

  cut.meta.sessionStats!.error = true;
  cut.meta.contextPressure!.seq = 5;
  cut.meta.contextBreakdown!.registered = false;
  await builder.refresh();
  assert.deepEqual(calls, [keys, keys]);
  assert.equal(fields().turns, undefined, 'even a matching seq may have stopped');
  assert.equal(fields().contextUsed, undefined);
  assert.equal(fields().contextSystemTokens, undefined);
  assert.equal(fields().inputTokens, 100);
});

test('a throwing view is isolated until the next successful batch read', async () => {
  const deps = makeDeps(makeSession());
  const cut = { ...projectionRead(deps.values, 9), error: new Error('failed unit') };
  cut.meta.sessionStats!.error = true;
  const calls: string[][] = [];
  let invalid = true;
  deps.projections = { getProjections: (_session, keys) => {
    calls.push([...keys]);
    if (invalid && keys.includes('contextBreakdown')) throw new Error('invalid view');
    return cut;
  } };
  const { builder, pushed } = makeBuilder(deps);
  const fields = () => (pushed.at(-1)!.payload as unknown as StatusSnapshotPayload).values;
  await builder.refresh();
  const keys = Object.keys(deps.values);
  assert.deepEqual(calls, [keys, ...keys.map(key => [key])]);
  assert.equal(fields().turns, undefined);
  assert.equal(fields().contextUsed, 281000);
  assert.equal(fields().contextSystemTokens, undefined);
  assert.equal(fields().inputTokens, 100);

  calls.length = 0;
  invalid = false;
  cut.meta.sessionStats!.error = false;
  cut.meta.tokenUsage!.error = true;
  await builder.refresh();
  assert.deepEqual(calls, [keys]);
  assert.equal(fields().turns, 3);
  assert.equal(fields().contextUsed, 281000);
  assert.equal(fields().contextSystemTokens, 1200);
  assert.equal(fields().inputTokens, undefined);
});

test('status_snapshot：失败容错 —— 投影缺失/抛错、jobs 读不了、git 失败全部降级为缺值', async () => {
  // 投影读取抛错 → 投影派生字段全缺，不抛。
  const session = makeSession();
  const deps = makeDeps(session, {
    projections: { getProjections: () => {
      throw new Error('projection broken');
    } },
  });
  const { builder, pushed } = makeBuilder(deps);
  await builder.refresh();
  const v = pushed[0]!.payload as unknown as StatusSnapshotPayload;
  assert.equal('turns' in v.values, false);
  assert.equal('steps' in v.values, false);
  assert.equal('inputTokens' in v.values, false);
  assert.equal('outputTokens' in v.values, false);
  assert.equal('cacheHitPct' in v.values, false);
  assert.equal('contextPct' in v.values, false);
  assert.equal('contextUsed' in v.values, false);
  assert.equal('contextMax' in v.values, false);
  assert.equal(v.values.sessionId, 'session-test', '非投影字段不受影响');

  // jobs 读不了 → runningTasks 缺；git 拒绝 → git 字段缺。
  const deps2 = makeDeps(session, {
    jobs: { list: () => {
      throw new Error('jobs broken');
    } },
    git: { get: async () => {
      throw new Error('git broken');
    } },
  });
  const { builder: builder2, pushed: pushed2 } = makeBuilder(deps2);
  await builder2.refresh();
  const v2 = pushed2[0]!.payload as unknown as StatusSnapshotPayload;
  assert.equal('runningTasks' in v2.values, false);
  assert.equal('gitBranch' in v2.values, false);
  assert.equal('worktree' in v2.values, false);
  assert.equal('gitDirty' in v2.values, false);
  assert.equal(v2.values.model, 'deepseek-v4-flash', '模型字段不受影响');

  // 投影服务不可用（null）→ 投影字段缺。
  const deps3 = makeDeps(session, { projections: null as unknown as ProjectionsLike });
  const { builder: builder3, pushed: pushed3 } = makeBuilder(deps3);
  await builder3.refresh();
  assert.equal('turns' in (pushed3[0]!.payload as unknown as StatusSnapshotPayload).values, false);
});

test('status_snapshot：malformed 事件安全忽略（turn/start 非数字 time、null）', async () => {
  const session = makeSession();
  const deps = makeDeps(session);
  const { builder, pushed } = makeBuilder(deps);

  await builder.onEvent({ type: 'turn/start', time: 'bad-time' } as never);
  await builder.onEvent(null as never);
  await builder.onEvent({} as never);
  await builder.onEvent({ type: 42 } as never);
  assert.equal(pushed.length, 1, 'malformed 事件不产生新推送');
  const v = pushed[0]!.payload as unknown as StatusSnapshotPayload;
  assert.equal('turnElapsedMs' in v.values, false, '非数字 time 不设 elapsed');

  // A good start followed by a malformed start must not keep reporting the
  // previous turn's elapsed time.
  await builder.onEvent({ type: 'turn/start', time: Date.now() - 1_000 });
  assert.equal(
    typeof (pushed.at(-1)!.payload as unknown as StatusSnapshotPayload).values.turnElapsedMs,
    'number',
  );
  await builder.onEvent({ type: 'turn/start', time: 'bad-time' } as never);
  assert.equal(
    'turnElapsedMs' in (pushed.at(-1)!.payload as unknown as StatusSnapshotPayload).values,
    false,
    'malformed start clears the stale elapsed instead of continuing the previous turn',
  );
});

test('status_snapshot：无来源字段缺值不伪造；统计字段来自官方投影', async () => {
  const session = makeSession();
  const deps = makeDeps(session);
  const { builder, pushed } = makeBuilder(deps);
  await builder.refresh();
  const values = (pushed[0]!.payload as unknown as StatusSnapshotPayload).values;
  for (const absent of ['sessionName', 'reasoningEffort', 'permissionSandbox']) {
    assert.equal(absent in values, false, `${absent} 无来源 → 缺省`);
  }
  // 统计字段已有官方来源：从投影读出而不是伪造。
  assert.equal(values.llmTimeMs, 1015000);
  assert.equal(values.toolTimeMs, 283000);
  assert.equal(values.avgTTFT, 1900);
  assert.equal(values.tokPerSec, 150);
  // 会话没有 usage 样本 → 缓存字段与比例未知（不继承 projection 的 0）。
  assert.equal('cacheReadTokens' in values, false);
  assert.equal('cacheWriteTokens' in values, false);
  assert.equal('cacheHitPct' in values, false);
});

test('status_snapshot：canPush 门控 —— tuiReady 前不推且不进去重状态', async () => {
  const session = makeSession();
  let ready = false;
  const deps = makeDeps(session, { canPush: () => ready, locale: () => 'zh' });
  const { builder, pushed } = makeBuilder(deps);

  await builder.refresh();
  assert.equal(pushed.length, 0, 'tuiReady 前不推');

  ready = true;
  await builder.refresh();
  assert.equal(pushed.length, 1, '门控放开后首个 refresh 正常推送');
  const payload = pushed[0]!.payload as unknown as StatusSnapshotPayload;
  assert.equal(payload.revision, 1, '门控期不消耗 revision');
});

test('status_snapshot：runningTasks 只计非终态；缺失 status 的 job 不计', async () => {
  const session = makeSession();
  const deps = makeDeps(session, {
    jobs: { list: () => [{ status: 'running' }, { status: 'killed' }, { status: 'failed' }, {}] },
  });
  const { builder, pushed } = makeBuilder(deps);
  await builder.refresh();
  const v = pushed[0]!.payload as unknown as StatusSnapshotPayload;
  assert.equal(v.values.runningTasks, 1, '仅 running 计 1（killed/failed/无 status 不计）');
});

test('status_snapshot：contextWindow 缺失时 context 整项隐藏（分母缺失规则）', async () => {
  const session = makeSession();
  const deps = makeDeps(session);
  deps.values.contextPressure = { projectedTokens: 281000 };
  const { builder, pushed } = makeBuilder(deps);
  await builder.refresh();
  const v = pushed[0]!.payload as unknown as StatusSnapshotPayload;
  assert.equal('contextPct' in v.values, false);
  assert.equal('contextUsed' in v.values, false);
  assert.equal('contextMax' in v.values, false, '分母缺失 → 整项隐藏');
});
