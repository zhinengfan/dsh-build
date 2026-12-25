export declare const maxDiffBytes: number;
export declare function gitChanges(cwd: string, args: string[], signal?: AbortSignal): Promise<string>;
export declare function missing(error: unknown): boolean;
export declare function canonicalDiff(path: string, fs?: {
    lstat(path: string): Promise<unknown>;
    realpath(path: string): Promise<string>;
}): Promise<string>;
export declare function cleanDisplayText(value: string): string;
export declare function canPreviewPath(file: {
    path: string;
    binary?: boolean;
    oversized?: boolean;
}): boolean;
export declare function isSensitivePreviewLine(line: string): boolean;
