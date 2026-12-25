import type { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { GoalView } from '@deepseek-ai/dsh-goal';
import type { PlanModeController } from '@deepseek-ai/dsh-plan-mode';
export type PlanStatus = ReturnType<PlanModeController['get']>;
export type GoalStatus = Pick<GoalView, 'objective' | 'roundsStarted' | 'maxGoalRounds' | 'phase' | 'activation'> & {
    blockedReason?: string;
};
export declare function planModeFor(ctx: Context, agent: Agent): PlanModeController | undefined;
export declare function planStatusFor(ctx: Context, agent: Agent): PlanStatus | undefined;
export declare function readPlanGoal(ctx: Context, agent: Agent): {
    plan?: PlanStatus;
    goal?: GoalStatus;
};
