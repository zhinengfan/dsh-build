import type { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type {} from '@deepseek-ai/dsh-agent-preset-registry';
import type { GoalView } from '@deepseek-ai/dsh-goal';
import type { PlanModeController } from '@deepseek-ai/dsh-plan-mode';

export type PlanStatus = ReturnType<PlanModeController['get']>;
export type GoalStatus = Pick<GoalView, 'objective' | 'roundsStarted' | 'maxGoalRounds' | 'phase' | 'activation'> & {
  blockedReason?: string;
};

export function planModeFor(ctx: Context, agent: Agent): PlanModeController | undefined {
  const presets = ctx.get('agentPresets');
  return presets?.composedPreset(agent.ctx) === undefined
    ? agent.ctx.get('planMode')
    : presets.serviceFor(agent, 'planMode');
}

export function planStatusFor(ctx: Context, agent: Agent): PlanStatus | undefined {
  const status = planModeFor(ctx, agent)?.get(agent);
  // During an open step the host can retain a pending intent that restores
  // the logged mode. That matches the current mode and has no visible change.
  if (status !== undefined && status.pending === status.active) return { active: status.active };
  return status;
}

export function readPlanGoal(ctx: Context, agent: Agent): { plan?: PlanStatus; goal?: GoalStatus } {
  const values: { plan?: PlanStatus; goal?: GoalStatus } = {};
  const presets = ctx.get('agentPresets');
  try {
    const status = planStatusFor(ctx, agent);
    if (status !== undefined) values.plan = status;
  } catch (error) {
    ctx.logger.debug('dsh-build: could not read plan status: %o', error);
  }
  try {
    // The official goal domain is a shared service. A preset can supply
    // its own instance. get() joins its durable projection with live activation.
    const goals = presets?.serviceFor(agent, 'goals') ?? agent.ctx.get('goals');
    const goal = goals?.get(agent);
    if (goal !== undefined) {
      const { objective, roundsStarted, maxGoalRounds, phase, activation, blockedReason } = goal;
      values.goal = {
        objective, roundsStarted, maxGoalRounds, phase, activation,
        ...(blockedReason === undefined ? {} : { blockedReason: blockedReason.message }),
      };
    }
  } catch (error) {
    ctx.logger.debug('dsh-build: could not read goal status: %o', error);
  }
  return values;
}
