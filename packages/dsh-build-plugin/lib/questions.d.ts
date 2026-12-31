import type { Agent } from '@deepseek-ai/dsh-agent';
import { type SessionEvent } from '@deepseek-ai/dsh-session';
import { type AskUserQuestionItem } from '@deepseek-ai/dsh-user-questions';
import type { EntryAddress, JsonValue, PresentationEvent, TuiAction } from './types.js';
type Response = Extract<TuiAction, {
    type: 'question-answer' | 'plan-review-decision';
}>;
export declare function questionToDto(item: AskUserQuestionItem): JsonValue;
/** A foreground answer belongs to a waterfall. A late answer belongs only
 * to a current continued record on the same agent, even after a rebind. */
export declare class QuestionBridge {
    private readonly owner;
    private readonly agent;
    private readonly push;
    private readonly live;
    private readonly projected;
    constructor(owner: EntryAddress, agent: Agent, push: (event: PresentationEvent) => void);
    install(): () => void;
    private ask;
    private watchTimeout;
    respond(action: Response): boolean;
    onEvent(event: SessionEvent): void;
    private readActive;
    private observe;
    private removeProjected;
    private publish;
    private refresh;
    private answerContinued;
    pendingCount(): number;
    pendingRequestIds(): string[];
    repushPending(): number;
    clear(): void;
}
export {};
