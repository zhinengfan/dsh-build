import type { Agent } from '@deepseek-ai/dsh-agent';
import type { UserMessage } from '@deepseek-ai/dsh-session';
import type { RuntimeState } from './state.js';
/** Composer that owns a draft submitted to another pane. */
export interface SubmissionSource {
    state: RuntimeState;
    agent: Agent;
    current(): boolean;
}
/** Return false before handing off an expired steer so the composer keeps its original draft. */
export declare function deliverSubmission(state: RuntimeState, agent: Agent, admitted: number, mode: 'queue' | 'steer', message: UserMessage): boolean;
export type SubmissionAcceptance = 'accepted' | 'not-accepted' | 'unknown';
/** Observe the official post-commit append boundary for one synchronous
 * handoff. A receipt fact only; no message copy, log rewrite, or retry.
 * Session.append invokes these observers synchronously after its log push.
 * The observer remains decisive even if the Inbox has already been claimed.
 */
export declare function observeSubmissionAcceptance(agent: Agent, id: string): {
    accepted: () => void;
    acceptance: () => SubmissionAcceptance;
    dispose: () => void | undefined;
};
