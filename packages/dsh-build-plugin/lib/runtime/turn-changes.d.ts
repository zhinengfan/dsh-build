import type { Context } from '@deepseek-ai/cordis';
import type { Session, SessionEvent } from '@deepseek-ai/dsh-session';
import type { WorkspaceChangedFile } from '@deepseek-ai/dsh-workspace-changes';
import type { TuiAction } from '../types.js';
export declare function cancelChangePreviews(session: Session): void;
export declare function installTurnChanges(ctx: Context): void;
export declare function sessionChangedFiles(session: object): Promise<WorkspaceChangedFile[]>;
export declare function turnChanges(session: object | undefined, events: SessionEvent[], turn: number, delivered: {
    path: string;
}[]): {
    token: string;
    seq: import("@deepseek-ai/dsh-session").SessionSeq;
    turn: number;
    snapshot: boolean;
    total: number;
    added: number;
    deleted: number;
    files: {
        path: string;
        display: string;
        added: number;
        deleted: number;
        binary: boolean;
        oversized: boolean;
        previewable: boolean;
        presented: boolean;
    }[];
} | undefined;
export declare function changePreview(session: Session, action: Extract<TuiAction, {
    type: 'change-preview';
}>, publish: (lines: string[]) => void, readDelivery?: (path: string, signal: AbortSignal) => Promise<string[]>): Promise<void>;
