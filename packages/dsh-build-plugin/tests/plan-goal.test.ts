import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Context } from '@deepseek-ai/cordis';
import { CommandDefinitionId } from '@deepseek-ai/dsh-commands';
import { CommandBridge, type CommandRuntimeLike } from '../src/commands.js';
import { setUiLocale } from '../src/i18n.js';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { readPlanGoal, planStatusFor } from '../src/runtime/plan-goal.js';

test('Plan comes from the live preset while Goal keeps the projection and runtime activation', () => {
  const ctx = new Context();
  const agent = { ctx } as Agent;
  let composed: string | undefined = 'standard';
  let plan: { active: boolean; pending?: boolean } | undefined = { active: true, pending: false };
  let goal = {
    objective: 'Keep the entire objective',
    roundsStarted: 2,
    maxGoalRounds: 8,
    phase: 'active',
    activation: 'armed',
  };
  const provider = { get: (owner: Agent) => {
    assert.equal(owner, agent);
    return goal;
  }};
  ctx.provide('planMode', { get: () => ({ active: true }) });
  ctx.provide('goals', provider);
  ctx.provide('agentPresets', {
    composedPreset: (agentCtx: Context) => {
      assert.equal(agentCtx, ctx);
      return composed;
    },
    serviceFor: (owner: Agent, name: string) => {
      assert.equal(owner, agent);
      return name === 'planMode' && plan !== undefined ? { get: () => plan } : undefined;
    },
  });

  assert.deepEqual(readPlanGoal(ctx, agent), { plan, goal });
  plan = { active: false, pending: true };
  goal = { ...goal, activation: 'disarmed' };
  assert.deepEqual(readPlanGoal(ctx, agent), { plan, goal });
  plan = undefined;
  assert.deepEqual(readPlanGoal(ctx, agent), { goal }, 'a preset without plan mode never reads the Base plan service');
  composed = undefined;
  assert.deepEqual(readPlanGoal(ctx, agent), { plan: { active: true }, goal }, 'an uncomposed agent uses its own global service');
});

test('bare Plan toggles pending or active intent and keeps non-off task arguments intact', async () => {
  const ctx = new Context();
  const agent = { ctx } as Agent;
  let status: NonNullable<ReturnType<typeof planStatusFor>> = { active: false };
  let busy = true;
  ctx.provide('planMode', { get: () => status });
  const lines: string[] = [];
  const commands: CommandRuntimeLike = {
    list: () => [{ name: 'plan', description: 'Plan', definitionId: CommandDefinitionId('@deepseek-ai/dsh-plan-mode') }],
    register: () => () => {},
    execute: async (_agent, line) => {
      lines.push(line);
      const requested = !line.endsWith(' off');
      status = busy ? { active: status.active, pending: requested } : { active: requested };
      return { result: { kind: 'success' } };
    },
  };
  const bridge = new CommandBridge(() => {}, () => {});
  setUiLocale('zh');
  for (const [before, token, expectedLine, text] of [
    [{ active: false }, '/plan', '/plan', '将在下一步进入计划模式'],
    [{ active: false, pending: true }, '/计划', '/plan off', '已取消进入计划模式'],
    [{ active: true }, '/plan', '/plan off', '将在下一步退出计划模式'],
    [{ active: true, pending: false }, '/计划', '/plan', '已取消退出，计划模式保持开启'],
  ] as const) {
    status = before;
    assert.deepEqual(await bridge.execute({ commands }, agent, token), { kind: 'executed', outcome: 'success', text });
    assert.equal(lines.at(-1), expectedLine);
  }
  busy = false;
  await bridge.execute({ commands }, agent, '/计划 off');
  assert.deepEqual(planStatusFor(ctx, agent), { active: false });
  await bridge.execute({ commands }, agent, '/plan 先列梳理步骤');
  assert.equal(lines.at(-1), '/plan 先列梳理步骤');
  assert.deepEqual(planStatusFor(ctx, agent), { active: true });
});
