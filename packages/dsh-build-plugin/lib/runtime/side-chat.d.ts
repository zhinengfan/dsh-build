import type { Context, Logger } from '@deepseek-ai/cordis';
import type { Agent, AgentHandle } from '@deepseek-ai/dsh-agent';
import { SIDE_CLOSED_RECORD, type PluginConfig, type PresentationEvent, type TuiAction } from '../types.js';
import { sideBoundary } from './session-fork.js';
import { type RuntimeState } from './state.js';
import { type ReceiptSink } from './submission-receipt.js';
declare module '@deepseek-ai/dsh-session/types' {
    interface PluginRecordMap {
        [SIDE_CLOSED_RECORD]: {
            child: string;
        };
    }
}
export interface OwnedSide {
    parentId: string;
    handle: AgentHandle;
    pane?: RuntimeState;
    opening: string;
    detach(): Promise<{
        pane?: RuntimeState;
        failures: unknown[];
    } | undefined>;
    released(): void;
}
export { sideBoundary };
export declare class SideChats {
    private ctx;
    private config;
    private state;
    private logger;
    private bindPane;
    private readonly sides;
    owned(): Generator<OwnedSide>;
    constructor(ctx: Context, config: PluginConfig, state: RuntimeState, logger: Logger, bindPane: (handle: AgentHandle, publish: (events: PresentationEvent[]) => void, existing?: RuntimeState) => Promise<RuntimeState>);
    private observed;
    private side;
    /** A stop names writers. Removing a parent only detaches its drawer. */
    detachParent(parent: Agent, stopped: ReadonlySet<string>): boolean;
    creating(stopped: ReadonlySet<string>): Generator<Promise<void>, void, unknown>;
    private conflict;
    private warn;
    private window;
    accepts(parent: Agent, address: NonNullable<TuiAction['sideWindow']>): boolean;
    private push;
    private show;
    open(parent: Agent): void;
    command(parent: Agent, input: string, fromSide: boolean, line?: string): void;
    private closeKey;
    private challenge;
    decide(parent: Agent, id: string, choice: 'apply' | 'cancel' | 'confirmed'): void;
    private snapshot;
    private closedChildren;
    private existingChild;
    private reconnect;
    private restore;
    private mount;
    private publish;
    private preparePane;
    recipient(parent: Agent, opening: string): import("./state.js").LiveSessionEntry | null | undefined;
    /** A main draft sent with /btw must change the receiving model, never
     * the main one. Reuse the ordinary side command and its claim chain. */
    openRecipientModel(parent: Agent, action: Extract<TuiAction, {
        type: 'submission-model';
    }>): boolean;
    submitFromMain(parent: Agent, action: Extract<TuiAction, {
        type: 'submit';
    }>, receipt?: ReceiptSink): Promise<void>;
    quotePane(parent: Agent, address: NonNullable<TuiAction['sideWindow']>): RuntimeState | undefined;
    private childAction;
    interact(parent: Agent | null, action: TuiAction, address: NonNullable<TuiAction['sideWindow']>): void;
    refreshSharedSettings(source: RuntimeState): void;
    stopForExit(cause: Parameters<Agent['cancel']>[0], handles: Set<AgentHandle>): Promise<void>;
}
