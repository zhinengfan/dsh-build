import type { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { WebTerminalInfo } from '@deepseek-ai/dsh-api-terminal-controller';
import { type PresentationEvent, type TuiAction } from '../types.js';
import type { ReceiptSink } from './submission-receipt.js';
type Submit = Extract<TuiAction, {
    type: 'shell-execute';
}>;
type TerminalAction = Extract<TuiAction, {
    type: 'user-terminal-input' | 'user-terminal-resize' | 'user-terminal-detach';
}>;
/** The window controls one attachment. The host retains its Session's process. */
export declare class UserTerminalBridge {
    private readonly ctx;
    private readonly push;
    private readonly isCurrent;
    private readonly lifetime;
    private readonly terminals;
    private readonly attachments;
    private readonly observedOwners;
    private view?;
    private readonly controller;
    constructor(ctx: Context, push: (event: PresentationEvent) => void, isCurrent: (agent: Agent) => boolean);
    open(agent: Agent, action: Submit, receipt: ReceiptSink): void;
    act(agent: Agent | null, action: TerminalAction): void;
    /** Unbind the exact window without interrupting its process or a sent command's receipt. */
    hideFor(agent: Agent): void;
    close(agent: Agent): Promise<boolean>;
    owns(info: WebTerminalInfo, session: Agent['session']): boolean;
    dispose(): Promise<void>;
    activeSessionIds(): string[];
    private observeOwner;
    private release;
    private observeExit;
    private shown;
    private hide;
    private finishHidden;
    private emit;
    private reject;
    private settle;
    private recordTerminalInput;
    private send;
    private state;
    private follow;
}
export {};
