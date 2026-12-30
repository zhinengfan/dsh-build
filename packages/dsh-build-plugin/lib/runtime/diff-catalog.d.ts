import { type PresentationEvent, type TuiAction } from '../types.js';
import { type ChangePreview, type PreviewIssue } from './change-safety.js';
type DiffEntry = {
    path: string;
    display: string;
    status: 'M' | 'A' | 'D' | 'R' | '?';
    added: number;
    deleted: number;
    source: 'git';
    unavailable?: PreviewIssue;
    staged: boolean;
    previewable: boolean;
    binary: boolean;
    oversized: boolean;
};
export declare function listDiffEntries(cwd: string, staged?: boolean, signal?: AbortSignal): Promise<{
    notice?: string | undefined;
    entries: DiffEntry[];
    worktree: string;
    staged: boolean;
}>;
export declare function readDiffPreview(cwd: string, path: string, staged: boolean, signal?: AbortSignal): Promise<ChangePreview>;
type Publish = (event: PresentationEvent) => void;
export declare function runDiffCommand(session: object, cwd: string, input: string, push: Publish, signal?: AbortSignal, revision?: number): Promise<{
    kind: "success" | "error";
    text: string;
} | {
    kind: "success";
}>;
export declare function diffPickerAction(session: object, cwd: string, action: Extract<TuiAction, {
    type: 'diff-picker';
}>, push: Publish): Promise<void>;
export {};
