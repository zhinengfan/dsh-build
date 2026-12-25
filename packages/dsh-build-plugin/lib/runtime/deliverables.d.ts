import type { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { SessionEvent } from '@deepseek-ai/dsh-session';
type PresentedFile = {
    path: string;
    description?: string;
};
/**
 * Keep the Host's executor and its result listener alive for admitted calls.
 * The live setting changes the next step's tool set.
 */
export declare function installDeliverables(ctx: Context, enabled: (sessionId: string) => boolean): ((agent: Agent) => void) | undefined;
/** One visible file per path in the finished turn, using its latest declaration. */
export declare function presentedFiles(events: readonly SessionEvent[], turn: number): PresentedFile[];
export {};
