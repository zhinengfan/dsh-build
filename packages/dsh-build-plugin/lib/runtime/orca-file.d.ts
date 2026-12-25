import { gitChanges } from './change-safety.js';
import { type CwdIdentity } from './repo-identity.js';
type Action = 'open' | 'diff';
interface Dependencies {
    env: NodeJS.ProcessEnv;
    probe: (cwd: string) => Promise<CwdIdentity>;
    git: typeof gitChanges;
    stat: (path: string) => Promise<{
        isFile(): boolean;
    }>;
    lstat: (path: string) => Promise<unknown>;
    realpath: (path: string) => Promise<string>;
    execFile: (cmd: string, argv: string[], options: {
        cwd: string;
        env: NodeJS.ProcessEnv;
        timeout: number;
        signal?: AbortSignal;
    }) => Promise<unknown>;
}
export declare function parseOrcaFile(action: Action, input: string): {
    path: string;
    staged: boolean | undefined;
} | undefined;
export declare function runOrcaFile(action: Action, input: string | {
    path: string;
    staged?: boolean;
}, cwd: string, signal?: AbortSignal, deps?: Dependencies): Promise<{
    kind: 'success' | 'error';
    text: string;
}>;
export {};
