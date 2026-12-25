/**
 * （permission-family-and-settings）测试 —— 权限族与设置面一批：
 *
 * - 常驻徽标数据面：status_snapshot 携带 `permission` 值（current 全值域
 *   preset key / `auto` / `custom`，按快照 locale 本地化；`auto` 独立文案
 *   「自动审查」，绝不呈现为「始终批准」）。
 * - Shift+Tab 环 / `/permission` 下拉数据面：选项来自进程级 `catalog()`
 *   实时内容（含 live `auto`；条件性预设按 catalog 在场/缺席两态），
 *   `defaultPreset` 随载荷下发（Rust 标记默认项），`revision` 挂
 *   permissionCatalogRevision（catalog 代际，危险确认门的时间基准）。
 * - catalog-changed 刷新：`refreshPermissionCatalogSurfaces` 重推环数据面
 *   并刷新快照（徽标一个事件循环内跟随）。
 * `suppressHostAutoSettingsPage` 以 `{ auto: false }` 调用宿主
 *   `settings.configure`；失败只记 warn 不阻塞启动。
 * 写校验文案（2-，hot-commit 语义）：宿主 `SETTINGS_CONFLICT` →
 *   「修订冲突」措辞。
 * - `auto` 中文标签（i18n 双语断言）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';

import {
  buildPermissionPickerEvent,
  buildPermissionPresetsEvent,
  computeCurrentPermission,
  refreshPermissionCatalogSurfaces,
} from '../src/pickers.js';
import { permissionApplyHintText, permissionPresetDisplayName } from '../src/commands.js';
import { suppressHostAutoSettingsPage } from '../src/config/user-settings.js';
import {
  captureChatSurfaceOwnership,
  chatSurfaceOwnershipHeld,
} from '../src/lifecycle.js';
import { RuntimeSnapshotBuilder } from '../src/runtime/snapshot.js';
import type { GitInfoCacheLike, JobsLike, ProjectionsLike } from '../src/runtime/snapshot.js';
import type { GitInfoSnapshot } from '../src/runtime/git-info.js';
import { handleAction } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { liveTableOf } from '../src/runtime/state.js';
import { setUiLocale, uiLocale } from '../src/i18n.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { PresentationEvent, TuiAction } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, clearTestWindow, windowOf } from './helpers/window.js';

function loggerStub(warn?: (message: string) => void): Logger {
  return {
    info: () => {},
    warn: warn ?? (() => {}),
    error: () => {},
    debug: () => {},
  } as unknown as Logger;
}

/** 宿主 0.2.0-rc.1 形状的 permissionPresets stub：进程级 catalog（options
 * contribution 序 + defaultPreset），live `auto` 挂在 options 尾部。
 * `resolve` 对 derived `custom` **抛错**（宿主合同：resolve 只认
 * 配置预设与 live auto）——与装机 dsh-permission-presets 同形。 */
function catalogPresetsStub(opts: {
  withAuto?: boolean;
  withPlan?: boolean;
  current?: string;
} = {}): Record<string, unknown> {
  const options: Array<Record<string, unknown>> = [
    { value: 'read-only', name: 'Read-only' },
    { value: 'workspace-write', name: 'Workspace Write' },
  ];
  if (opts.withPlan) options.push({ value: 'plan', name: 'Plan' });
  if (opts.withAuto) options.push({ value: 'auto', name: 'auto' });
  return {
    catalog: () => ({
      options,
      defaultOptions: options.filter((o) => o.value !== 'auto'),
      defaultPreset: 'workspace-write',
    }),
    resolve: (n: string) => {
      if (n === 'custom') {
        throw new Error(`not a configured preset: ${n}`);
      }
      if (n === 'auto') return { sandbox: 'danger-full-access', approval: 'ask' };
      if (n === 'plan') return { sandbox: 'read-only', approval: 'ask' };
      if (n === 'read-only') return { sandbox: 'read-only', approval: 'ask' };
      return { sandbox: 'workspace-write', approval: 'ask' };
    },
    optionOf: (n: string) => {
      const found = options.find((o) => o.value === n);
      return found ? { ...found } : { value: n, name: n };
    },
    current: () => opts.current ?? 'workspace-write',
  };
}

function ctxWith(services: Record<string, unknown>): Context {
  return { get: (key: string): unknown => services[key] } as unknown as Context;
}

interface Harness {
  state: RuntimeState;
  pushed: PresentationEvent[];
}

/** Session 读面桩（current(session) 只消费 snapshotEvents 读面）。 */
function sessionStub(): NonNullable<RuntimeState['session']> {
  return {
    id: 'session-c4',
    header: { id: 'session-c4', cwd: '/work' },
    snapshotEvents: () => [],
  } as unknown as NonNullable<RuntimeState['session']>;
}

/** Minimal RuntimeState（权限面所需字段 + tuiReady native 捕获）。 */
function makeState(): Harness {
  const pushed: PresentationEvent[] = [];
  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions: null,
    session: {
      id: 'session-c4',
      header: { id: 'session-c4', cwd: '/work' },
      snapshotEvents: () => [],
    },
    handle: null,
    native: {
      startTui: () => {},
      pushEvents: (batch: PresentationEvent[]) => {
        pushed.push(...batch);
      },
      dispose: () => {},
    },
    batcher: null,
    disposeListener: null,
    disposeVisibilityWatch: null,
    toolPresenter: null,
    approvalAnswerer: null,
    disposeApproval: null,
    questionBridge: null,
    commandBridge: null,
    disposeCommands: null,
    disposeQueueWatch: null,
    configStore: null,
    displayEffective: null,
    statusEffective: null,
    languageEffective: 'zh',
    startupModeEffective: 'fullscreen',
    sessionStartupEffective: 'claim',
    jobOutputThrottleEffective: null,
    settingsScope: 'user',
    settingsRevision: 0,
    lastScreenMode: null,
    thinkingCollapsed: true,
    recomputeConfigs: null,
    restartBusy: false,
    inputLockRequestId: null,
    tuiReady: true,
    modelSelectionRef: { current: undefined, assembled: undefined },
    modelCatalogRevision: 0,
    permissionCatalogRevision: 0,
    disposeAdaptersWatch: null,
    disposePermissionCatalogWatch: null,
    lastSeq: 0,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    workSurfaces: null,
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  return { state, pushed };
}

setUiLocale('zh');


test('C4：permission picker 选项来自 catalog()（含 live auto），defaultPreset 随载荷下发', () => {
  const { state } = makeState();
  bindTestWindow(state, { session: sessionStub() });
  const ev = buildPermissionPickerEvent(
    ctxWith({ permissionPresets: catalogPresetsStub({ withAuto: true }) }),
    state,
  );
  assert.equal(ev.kind, 'permission_picker');
  const payload = ev.payload as {
    options: Array<{ value: string; name: string; sandbox?: string }>;
    currentValue: string;
    defaultPreset: string;
    revision: number;
  };
  assert.deepEqual(
    payload.options.map((o) => o.value),
    ['read-only', 'workspace-write', 'auto'],
    'options = catalog contribution 序，live auto 在场',
  );
  assert.equal(payload.defaultPreset, 'workspace-write', 'defaultPreset 供 Rust 标记默认项');
  assert.equal(payload.currentValue, 'workspace-write');
  assert.equal(payload.revision, 1, 'catalog 代际自增并随载荷下发');
  assert.equal(state.permissionCatalogRevision, 1);
  // 条件性预设按 catalog 在场/缺席两态：catalog 没有 plan → 载荷没有 plan。
  const noPlan = buildPermissionPickerEvent(
    ctxWith({ permissionPresets: catalogPresetsStub({ withAuto: true }) }),
    state,
  );
  assert.equal(
    ((noPlan.payload as { options: { value: string }[] }).options ?? []).some(
      (o) => o.value === 'plan',
    ),
    false,
    '缺席的条件性预设不静态推导',
  );
  const withPlan = buildPermissionPickerEvent(
    ctxWith({ permissionPresets: catalogPresetsStub({ withAuto: true, withPlan: true }) }),
    state,
  );
  assert.equal(
    ((withPlan.payload as { options: { value: string }[] }).options ?? []).some(
      (o) => o.value === 'plan',
    ),
    true,
    '在场的条件性预设出现在列表（含 auto 之外的插件贡献）',
  );
});

test('C4：catalog 热变化后 revision 推进 —— 下一轮 picker/环载荷即新代际', () => {
  const { state, pushed } = makeState();
  bindTestWindow(state, { session: sessionStub() });
  const ctx = ctxWith({ permissionPresets: catalogPresetsStub({ withAuto: false }) });
  const first = buildPermissionPickerEvent(ctx, state);
  assert.equal((first.payload as { revision: number }).revision, 1);
  // catalog-changed → 环重推（refresh helper，模拟 lifecycle 订阅臂），代际推进。
  refreshPermissionCatalogSurfaces(ctx, state);
  assert.equal(pushed.at(-1)?.kind, 'permission_presets', 'helper 重推环数据面');
  assert.equal((pushed.at(-1)!.payload as { revision: number }).revision, 2);
  const second = buildPermissionPickerEvent(ctx, state);
  assert.equal((second.payload as { revision: number }).revision, 3, '每次构建自增');
});

test('C4：环数据面与 picker 同形、不开浮层；catalog-changed 刷新走 helper', () => {
  const { state, pushed } = makeState();
  bindTestWindow(state, { session: sessionStub() });
  const ctx = ctxWith({ permissionPresets: catalogPresetsStub({ withAuto: true }) });
  const ring = buildPermissionPresetsEvent(ctx, state);
  assert.ok(ring !== null);
  assert.equal(ring!.kind, 'permission_presets');
  const payload = ring!.payload as { revision: number; options: { value: string }[] };
  assert.equal(payload.revision, 1);
  assert.deepEqual(
    payload.options.map((o) => o.value),
    ['read-only', 'workspace-write', 'auto'],
  );
  // helper：重推 permission_presets（catalog 热变化后的下一轮环）。
  const before = pushed.length;
  refreshPermissionCatalogSurfaces(ctx, state);
  assert.ok(pushed.length > before, 'helper 推送了环数据面');
  const last = pushed.at(-1)!;
  assert.equal(last.kind, 'permission_presets');
  assert.equal(
    (last.payload as { revision: number }).revision,
    2,
    '环载荷携带推进后的 catalog 代际',
  );
  // 服务缺失：helper 静默（启动数据面不打扰），不推不崩。
  const quiet = makeState();
  refreshPermissionCatalogSurfaces(ctxWith({}), quiet.state);
  assert.equal(quiet.pushed.length, 0);
  // tuiReady 前：不推（与 pushControlNew ready 门控一致）。
  const notReady = makeState();
  notReady.state.tuiReady = false;
  clearTestWindow(notReady.state);
  assert.equal(notReady.state.activeSessionId, null, 'empty-window fixture clears the selector');
  assert.equal(liveTableOf(notReady.state).size, 0, 'empty-window fixture removes the entry');
  assert.equal(notReady.state.session, null);
  assert.equal(notReady.state.handle, null);
  refreshPermissionCatalogSurfaces(ctxWith({ permissionPresets: catalogPresetsStub() }), notReady.state);
  assert.equal(notReady.pushed.length, 0);
});


type PermissionFact = { preset: string; sandbox?: string; name?: string } | null;

async function badgeSnapshot(
  permission: PermissionFact,
  locale: 'zh' | 'en',
): Promise<Record<string, unknown>> {
  const values: Record<string, unknown> = {};
  const builder = new RuntimeSnapshotBuilder(
    {
      session: () => ({
        seq: 5,
        header: { id: 's', cwd: '/work' },
        snapshotEvents: () => [],
      }),
      currentSelection: () => null,
      permission: () => permission,
      sessionName: () => null,
      projections: {
        getProjections: () => ({ asOfSeq: 0, values: {}, meta: {} }),
      } as unknown as ProjectionsLike,
      jobs: { list: () => [] } as JobsLike,
      git: { get: async () => null } as GitInfoCacheLike,
      canPush: () => true,
      locale: () => locale,
    },
    (event) => {
      values.locale = (event.payload as { values: Record<string, unknown> }).values.locale;
      Object.assign(values, (event.payload as { values: Record<string, unknown> }).values);
    },
  );
  await builder.refresh();
  return values;
}

test('C4：快照 permission 值 = current 全值域，auto 独立文案（zh 自动审查 / en Auto review）', async () => {
  const zh = await badgeSnapshot({ preset: 'auto', sandbox: 'danger-full-access' }, 'zh');
  assert.equal(zh.permission, '自动审查', 'auto 的独立中文文案（宿主 autoAdmit 集成语义）');
  assert.notEqual(zh.permission, '始终批准');
  assert.equal(zh.permissionSandbox, 'danger-full-access', '沙箱原值并存（状态行 registry 项）');
  // 徽标值随当前 UI locale（生产 deps.locale === uiLocale，单一事实源）。
  setUiLocale('en');
  const en = await badgeSnapshot({ preset: 'auto', sandbox: 'danger-full-access' }, 'en');
  assert.equal(en.permission, 'Auto review');
  assert.equal(en.locale, 'en');
  setUiLocale('zh');
  const zhPreset = await badgeSnapshot({ preset: 'workspace-write', sandbox: 'workspace-write' }, 'zh');
  assert.equal(zhPreset.permission, '工作区读写');
});


test('C4 修复轮：custom 派生值徽标 —— 生产链 current(session)=custom、resolve 抛错，徽标仍出', async () => {
  const { state } = makeState();
  bindTestWindow(state, { session: sessionStub() });
  // 生产 producer：宿主同形 stub —— current 返回 custom、resolve 对 custom
  // 抛错（旧实现的抛错路径让徽标整段消失）。
  const fact = computeCurrentPermission(
    ctxWith({ permissionPresets: catalogPresetsStub({ current: 'custom' }) }),
    state,
  );
  assert.ok(fact !== null, 'custom 是合法 current 值 → 权限事实存在（M1 断链已修）');
  assert.equal(fact!.preset, 'custom');
  assert.equal(fact!.sandbox, undefined, 'custom 无 spec：沙箱缺省（逐项降级，不含猜测值）');
  // 生产链：徽标由该事实折出快照值（不再是直接注入 {preset:'custom'} 桩形）。
  setUiLocale('zh');
  const values = await badgeSnapshot(fact, 'zh');
  assert.equal(values.permission, '自定义', 'custom 徽标仍出（currentValue 直接呈现）');
  assert.equal(values.permissionSandbox, undefined, '沙箱缺值逐项隐藏，状态行不伪造');
  setUiLocale('en');
  const enValues = await badgeSnapshot(fact, 'en');
  assert.equal(enValues.permission, 'Custom', 'en 态官方 optionOf 名优先');
  setUiLocale('zh');
});

test('C4 修复轮（F6）：徽标官方名透传 —— 未映射第三方贡献预设不再露裸键名', async () => {
  const { state } = makeState();
  bindTestWindow(state, { session: sessionStub() });
  const fact = computeCurrentPermission(
    ctxWith({ permissionPresets: catalogPresetsStub({ current: 'plan', withPlan: true }) }),
    state,
  );
  assert.ok(fact !== null);
  assert.equal(fact!.name, 'Plan', 'optionOf 名透传（快照与列表面同源）');
  setUiLocale('zh');
  const values = await badgeSnapshot(fact, 'zh');
  assert.equal(values.permission, 'Plan', '未映射预设显示官方名，不是裸键 plan');
  // 可解析 preset 的沙箱照旧并存。
  assert.equal(fact!.sandbox, 'read-only');
});


test('C4：permissionPresetDisplayName 双语三处统一（zh 表含 auto；en 官方名优先）', () => {
  // locale 即当前 UI locale（快照 deps.locale 同源）——按 locale 分段断言。
  setUiLocale('zh');
  assert.equal(permissionPresetDisplayName('auto', 'auto'), '自动审查');
  assert.equal(permissionPresetDisplayName('workspace-write', 'Workspace Write'), '工作区读写');
  assert.equal(permissionPresetDisplayName('org-custom', 'Enterprise'), 'Enterprise', '未映射预设 zh 态回退官方名');
  assert.equal(permissionPresetDisplayName('org-custom', ''), 'org-custom', '未映射且无官方名回退原始键，永不编造');
  setUiLocale('en');
  assert.equal(permissionPresetDisplayName('auto', 'auto'), 'Auto review', '官方名缺失（裸键名）→ 本地 en 列');
  assert.equal(permissionPresetDisplayName('workspace-write', 'Workspace Write'), 'Workspace Write', 'en 官方名优先（DSH 数据不译）');
  // 提示条（permissionApplyHintText 走同一键表）。
  assert.match(permissionApplyHintText('auto'), /Auto review/);
  setUiLocale('zh');
  assert.match(permissionApplyHintText('auto'), /自动审查/);
  assert.match(permissionApplyHintText('auto'), /auto/);
  assert.equal(uiLocale(), 'zh');
});


test('C4：suppressHostAutoSettingsPage 以 {auto:false} 调用 configure，返回 disposer', () => {
  const calls: Array<{ auto?: boolean }> = [];
  let disposed = false;
  const ctx = {
    settings: {
      configure: (presentation: { auto?: boolean }) => {
        calls.push(presentation);
        return () => {
          disposed = true;
        };
      },
    },
  } as unknown as Context;
  const dispose = suppressHostAutoSettingsPage(ctx, loggerStub());
  assert.deepEqual(calls, [{ auto: false }], 'configure({ auto: false })（E3 一行策略）');
  dispose();
  assert.ok(disposed, 'disposer 随 effect 卸载');
});

test('C4：configure 抛错（服务未就绪/重复注册）→ warn 不阻塞启动，返回 no-op', () => {
  const warnings: string[] = [];
  const ctx = {
    settings: {
      configure: () => {
        throw new Error('permission: already registered');
      },
    },
  } as unknown as Context;
  const dispose = suppressHostAutoSettingsPage(ctx, loggerStub((message) => warnings.push(message)));
  assert.doesNotThrow(() => dispose(), 'no-op disposer 可安全调用');
  assert.equal(warnings.length, 1);
  assert.match(warnings[0]!, /non-blocking/);
});



test('C4：live auto 的 sandbox = danger-full-access → 载荷携带，Rust 危险门按既有判定覆盖它', () => {
  const { state } = makeState();
  bindTestWindow(state, { session: sessionStub() });
  const ev = buildPermissionPickerEvent(
    ctxWith({ permissionPresets: catalogPresetsStub({ withAuto: true }) }),
    state,
  );
  const payload = ev.payload as { options: Array<{ value: string; sandbox?: string }> };
  const auto = payload.options.find((o) => o.value === 'auto');
  assert.equal(auto?.sandbox, 'danger-full-access', '宿主 AUTO_PRESET_SPEC 的执行包随载荷折出');
});

// 确认权限变更时重新核对目录代际。

/** 复验测试的 state：bridge 捕获提交行 + handle 绑定 agent。 */
function confirmHarness(ctxServices: Record<string, unknown>): {
  state: RuntimeState;
  pushed: PresentationEvent[];
  executed: string[];
  ctx: Context;
} {
  const harness = makeState();
  const { state, pushed } = harness;
  bindTestWindow(state, { session: sessionStub() });
  const executed: string[] = [];
  bindTestWindow(state, {
    commandBridge: {
      execute: async (_runtime: unknown, _agent: unknown, line: string) => {
        executed.push(line);
        return { kind: 'executed' };
      },
    } as unknown as RuntimeState['commandBridge'],
  });
  bindTestWindow(state, { handle: { agent: { id: 'agent-1' } } as unknown as RuntimeState['handle'] });
  const ctx = ctxWith(ctxServices);
  return { state, pushed, executed, ctx };
}

const tick = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 10));

test('C4 修复轮（M3）：复验通过 → 提交官方命令 + 环回推（通过态）', async () => {
  const pp = catalogPresetsStub({ withAuto: true, current: 'read-only' });
  const { state, pushed, executed, ctx } = confirmHarness({
    permissionPresets: pp,
    commands: { list: () => [] },
  });
  // 代际对齐：环构建一次（permissionCatalogRevision 自增），token 携带它。
  const ring = buildPermissionPresetsEvent(ctx, state);
  assert.ok(ring !== null);
  const revision = (ring!.payload as { revision: number }).revision;
  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'permission-confirm',
    preset: 'auto',
    revision,
    armedCurrent: 'read-only',
  } as unknown as TuiAction);
  await tick();
  assert.deepEqual(executed, ['/permission auto'], '复验通过 → 官方 /permission 命令（唯一写通道）');
  assert.ok(
    pushed.some((e) => e.kind === 'permission_presets'),
    '应用后环数据面回推（current 回写点，与 command-submit 臂同款）',
  );
});

test('C4 修复轮（M3）：代际过期 → 拦截（错误卡 + 重推列表，官方命令不落地）', async () => {
  const pp = catalogPresetsStub({ withAuto: true, current: 'read-only' });
  const { state, pushed, executed, ctx } = confirmHarness({
    permissionPresets: pp,
    commands: { list: () => [] },
  });
  // 目录在武装后重推过（catalog-changed）：Rust 门对照的是旧 DTO —— 这里的
  // 代际差就是 Rust 盲窗。
  state.permissionCatalogRevision = 7;
  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'permission-confirm',
    preset: 'auto',
    revision: 3,
    armedCurrent: 'read-only',
  } as unknown as TuiAction);
  await tick();
  assert.deepEqual(executed, [], '代际不符 → 官方命令绝不提交');
  const stale = pushed.filter((e) => e.kind === 'command_result').at(-1);
  assert.match(
    ((stale?.payload as { text?: string }).text ?? ''),
    /确认已失效|Confirmation expired/,
    '错误卡可见',
  );
  assert.ok(
    pushed.some((e) => e.kind === 'permission_picker'),
    '重推列表（回到最新目录的下拉）',
  );
});

test('C4 修复轮（M3）：值漂移两态 —— 不在 catalog / 不再危险 → 拦截', async () => {
  // 代际一致，但武装值已被目录移除。
  const removed = catalogPresetsStub({ withAuto: true, current: 'read-only' });
  {
    const { state, pushed, executed, ctx } = confirmHarness({
      permissionPresets: removed,
      commands: { list: () => [] },
    });
    const ring = buildPermissionPresetsEvent(ctx, state);
    const revision = (ring!.payload as { revision: number }).revision;
    handleAction(ctx, {} as never, state, loggerStub(), {
      type: 'permission-confirm',
      preset: 'danger-full-access',
      revision,
      armedCurrent: 'read-only',
    } as unknown as TuiAction);
    await tick();
    assert.deepEqual(executed, [], '目录中已不存在的值 → 拦截');
    assert.ok(pushed.some((e) => e.kind === 'permission_picker'));
  }
  // 代际一致、值在目录，但危险等级已变（spec 不再是 danger-full-access）
  // —— 用户确认的对象（危险等级）不复存在，不作数。
  const nerfed = catalogPresetsStub({ current: 'read-only' });
  nerfed.resolve = (n: string) => {
    if (n === 'read-only') return { sandbox: 'read-only', approval: 'ask' };
    return { sandbox: 'workspace-write', approval: 'ask' };
  };
  {
    const { state, pushed, executed, ctx } = confirmHarness({
      permissionPresets: nerfed,
      commands: { list: () => [] },
    });
    const ring = buildPermissionPresetsEvent(ctx, state);
    const revision = (ring!.payload as { revision: number }).revision;
    handleAction(ctx, {} as never, state, loggerStub(), {
      type: 'permission-confirm',
      preset: 'workspace-write',
      revision,
      armedCurrent: 'read-only',
    } as unknown as TuiAction);
    await tick();
    assert.deepEqual(executed, [], '危险等级已变 → 拦截');
    assert.ok(pushed.some((e) => e.kind === 'permission_picker'));
  }
});

test('C4 修复轮（XF-C）：代际一致但现读 selection 已漂（事件外）→ 拦截', async () => {
  // 代际半边看不见的窗口：武装后宿主内部改了 effective selection —— 无
  // catalog-changed、无环重推，`permissionCatalogRevision` 不动；token 里的
  // 武装时刻 current（`armedCurrent`）与终门现读值不再一致 → fail-closed。
  const pp = catalogPresetsStub({ withAuto: true, current: 'read-only' });
  const { state, pushed, executed, ctx } = confirmHarness({
    permissionPresets: pp,
    commands: { list: () => [] },
  });
  const ring = buildPermissionPresetsEvent(ctx, state);
  assert.ok(ring !== null);
  const revision = (ring!.payload as { revision: number }).revision;
  // 事件外漂移：只有现读面变了，代际/目录原封不动。
  pp.current = () => 'workspace-write';
  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'permission-confirm',
    preset: 'auto',
    revision,
    armedCurrent: 'read-only',
  } as unknown as TuiAction);
  await tick();
  assert.deepEqual(executed, [], '现读 ≠ 武装时刻 current → 官方命令绝不提交');
  const stale = pushed.filter((e) => e.kind === 'command_result').at(-1);
  assert.match(
    ((stale?.payload as { text?: string }).text ?? ''),
    /确认已失效|Confirmation expired/,
    '错误卡可见',
  );
  assert.ok(
    pushed.some((e) => e.kind === 'permission_picker'),
    '重推列表（回到最新目录的下拉）',
  );

  // Rust 侧武装时环无 current（`armedCurrent` = null）→ 无从核对新鲜度，
  // 同样一律拒绝（fail-closed）。
  const ppNoCurrent = catalogPresetsStub({ withAuto: true, current: 'read-only' });
  const harness2 = confirmHarness({
    permissionPresets: ppNoCurrent,
    commands: { list: () => [] },
  });
  const ring2 = buildPermissionPresetsEvent(harness2.ctx, harness2.state);
  const revision2 = (ring2!.payload as { revision: number }).revision;
  handleAction(harness2.ctx, {} as never, harness2.state, loggerStub(), {
    type: 'permission-confirm',
    preset: 'auto',
    revision: revision2,
    armedCurrent: null,
  } as unknown as TuiAction);
  await tick();
  assert.deepEqual(harness2.executed, [], 'null armedCurrent → 拒绝');
});


test('C4 修复轮（M5）：表面所有权 —— rebind/dispose 后迟到的回调身份失配', () => {
  const { state } = makeState();
  const agent1 = { id: 'agent-1' };
  bindTestWindow(state, { handle: { agent: agent1 } as unknown as RuntimeState['handle'] });
  const store1 = { tag: 'store-1' };
  bindTestWindow(state, { configStore: store1 as unknown as RuntimeState['configStore'] });
  const owned = captureChatSurfaceOwnership(state);
  assert.ok(chatSurfaceOwnershipHeld(state, owned), '安装时刻所有权成立');

  // rebind：换 agent + 换 store（enterChat 的重装路径）—— 旧回调身份失配。
  bindTestWindow(state, { handle: { agent: { id: 'agent-2' } } as unknown as RuntimeState['handle'] });
  bindTestWindow(state, { configStore: { tag: 'store-2' } as unknown as RuntimeState['configStore'] });
  assert.equal(chatSurfaceOwnershipHeld(state, owned), false, '旧 agent/store 的迟到调用被丢弃');

  // dispose：严格零副作用。
  const ownedNow = captureChatSurfaceOwnership(state);
  assert.ok(chatSurfaceOwnershipHeld(state, ownedNow));
  state.disposed = true;
  assert.equal(chatSurfaceOwnershipHeld(state, ownedNow), false, 'disposed 后一律不持有');
  state.disposed = false;
});

test('C4 修复轮（M5）：快照 builder dispose 后迟到的 git 结果零推送', async () => {
  let resolveGit: ((value: GitInfoSnapshot | null) => void) | undefined;
  const pushes: PresentationEvent[] = [];
  const builder = new RuntimeSnapshotBuilder(
    {
      session: () => ({
        seq: 5,
        header: { id: 's', cwd: '/work' },
        snapshotEvents: () => [],
      }),
      currentSelection: () => null,
      permission: () => ({ preset: 'workspace-write', sandbox: 'workspace-write' }),
      sessionName: () => null,
      projections: null,
      jobs: null,
      git: {
        get: () =>
          new Promise((resolve) => {
            resolveGit = resolve;
          }),
      },
      canPush: () => true,
      locale: () => 'zh',
    },
    (event) => pushes.push(event),
  );
  const refreshing = builder.refresh();
  // git 读取在途时 dispose（重绑/卸载窗口）—— await 后、推送前的核对生效。
  builder.dispose();
  resolveGit!(null);
  await refreshing;
  assert.equal(pushes.length, 0, 'dispose 后严格零推送（N1：快照含异步 git，不在一个事件循环内）');
});
