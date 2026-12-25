import type { Agent } from '@deepseek-ai/dsh-agent';
import type { RuntimeState } from './state.js';
/** Composer that owns a draft submitted to another pane. */
export interface SubmissionSource {
    state: RuntimeState;
    agent: Agent;
    current(): boolean;
}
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
