import type { Context } from '@deepseek-ai/cordis';
import type { Session, SessionEvent } from '@deepseek-ai/dsh-session';
import type { TuiAction } from '../types.js';
import { type ChangePreview } from './change-safety.js';
export declare function cancelChangePreviews(session: Session): void;
export declare function installTurnChanges(ctx: Context): void;
export declare function turnChanges(session: object | undefined, events: SessionEvent[], turn: number, delivered: {
    path: string;
}[]): {
    seq: number;
    turn: number;
    unavailable: "incomplete" | "released";
} | {
    token: string;
    seq: import("@deepseek-ai/dsh-session").SessionSeq;
    turn: number;
    snapshot: boolean;
    total: number;
    added: number;
    deleted: number;
    files: {
        presented: boolean;
        unavailable?: import("./change-safety.js").PreviewIssue | undefined;
        path: string;
        display: string;
        added: number;
        deleted: number;
        binary: boolean;
        oversized: boolean;
        previewable: boolean;
    }[];
} | undefined;
type PreviewAction = Extract<TuiAction, {
    type: 'change-preview';
}>;
export declare function changePreview(session: Session, action: PreviewAction, publish: (preview: ChangePreview) => void): Promise<void>;
export {};
