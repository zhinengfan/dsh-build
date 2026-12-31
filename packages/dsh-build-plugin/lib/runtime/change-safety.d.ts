import { sensitiveDiagnostic } from './model-diagnostics.js';
export declare const maxDiffBytes: number;
export declare function gitChanges(cwd: string, args: string[], signal?: AbortSignal): Promise<string>;
export declare function missing(error: unknown): boolean;
export declare function inside(root: string, path: string): boolean;
export interface FileChecks {
    stat(path: string): Promise<{
        isFile(): boolean;
        dev?: number;
        ino?: number;
        size?: number;
    }>;
    lstat(path: string): Promise<unknown>;
    realpath(path: string): Promise<string>;
    access(path: string, mode: number): Promise<void>;
}
export declare function canonicalDiff(path: string, fs?: Pick<FileChecks, 'lstat' | 'realpath'>): Promise<string>;
/** Only a deleted Git entry may have no current file. Verify actual read access, not a mode guess. */
export declare function inspectChangeFile(path: string, root: string | undefined, allowDeleted: boolean, fs?: FileChecks): Promise<{
    issue: "outside";
    target?: undefined;
    info?: undefined;
} | {
    issue: "notFile";
    target?: undefined;
    info?: undefined;
} | {
    target: string;
    info: void | {
        isFile(): boolean;
        dev?: number;
        ino?: number;
        size?: number;
    };
    issue?: undefined;
}>;
export type PreviewIssue = 'binary' | 'oversized' | 'restricted' | 'incomplete' | 'released' | 'no-git' | 'no-text';
export type ChangePreview = {
    lines: string[];
    unavailable?: PreviewIssue;
};
export declare function unavailable(reason: PreviewIssue): ChangePreview;
export declare function cleanDisplayText(value: string): string;
export declare function previewIssue(file: {
    path: string;
    binary?: boolean;
    oversized?: boolean;
}): PreviewIssue | undefined;
export declare const previewBudget: number;
export declare const isSensitivePreviewLine: typeof sensitiveDiagnostic;
export declare function previewAllowed(hunks: readonly {
    lines: readonly string[];
}[]): boolean;
