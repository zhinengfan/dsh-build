import type { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { FileAttachmentRef } from '@deepseek-ai/dsh-attachment';
import type { CommandFileReceiptResolver } from '@deepseek-ai/dsh-commands';
import type { CommandSubmitAttachment } from '@deepseek-ai/dsh-commands/types';
import type { Session } from '@deepseek-ai/dsh-session';
import type { ExitDrafts, ModelDrafts } from '../types.js';
import type { SubmitImagePayload } from '../attachments.js';
import type { LiveSessionEntry } from './state.js';
export interface FileReferenceServiceLike {
    list(agent: Agent, query: string, signal: AbortSignal): Promise<readonly {
        path: string;
        kind: 'file' | 'directory';
    }[]>;
}
export interface SelectedFile {
    path: string;
    order: number;
}
export declare function currentCommand(session: Session): {
    session: Session;
    submissionId?: string;
    drafts?: ExitDrafts & ModelDrafts;
} | undefined;
export declare function commandExitDrafts(session: Session): (ExitDrafts & ModelDrafts) | undefined;
export declare function withCommandSubmission<T>(session: Session, submissionId: string | undefined, execute: () => Promise<T>, drafts?: ExitDrafts & ModelDrafts): Promise<T>;
export declare class CommandFileReceipts {
    private readonly receipts;
    readonly resolve: CommandFileReceiptResolver;
    begin(session: Session, submissionId: string, live: () => boolean): {
        stage: (attachment: FileAttachmentRef) => CommandSubmitAttachment;
        dispose: () => void;
    };
}
export declare function installCommandFileReceipts(ctx: Context): void;
export declare function beginCommandFiles(ctx: Context, session: Session, submissionId: string, live: () => boolean): {
    stage: (attachment: FileAttachmentRef) => CommandSubmitAttachment;
    dispose: () => void;
};
export declare function trackCommandAdmission(entry: LiveSessionEntry): {
    signal: AbortSignal;
    cancel(): boolean;
    dispose(): void;
};
export declare function cancelCommandAdmissions(entry: LiveSessionEntry): void;
export declare function saveSelectedFile(ctx: Context, agent: Agent, candidate: SelectedFile, signal: AbortSignal, live: () => boolean): Promise<FileAttachmentRef>;
export declare function commandImage(image: SubmitImagePayload): CommandSubmitAttachment;
