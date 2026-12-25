import { FiberState, type Context } from '@deepseek-ai/cordis';
interface Profile {
    dir?: string;
    name?: string;
    home?: string;
    installAnchor?: string;
}
interface HookEntry {
    disabled?: boolean;
    subtree?: Loader;
    options?: {
        id?: string;
        name: string;
        disabled?: boolean;
        config?: {
            configPath?: string;
        };
    };
    fiber?: {
        state: FiberState;
    };
}
interface Loader {
    entries?(): Iterable<HookEntry>;
    store?: Record<string, HookEntry>;
}
export interface ProbeOptions {
    env: NodeJS.ProcessEnv;
    home: string;
    profile?: Profile;
    entry?: HookEntry;
    bootMs?: number;
    baselines?: Map<string, BootConfig>;
}
interface FileStamp {
    ino: number;
    mtimeMs: number;
    ctimeMs: number;
    size: number;
}
type BootConfig = {
    existed: false;
    valid: false;
} | (FileStamp & {
    existed: true;
    valid: boolean;
    sha256: string;
});
export declare function packageVersion(path?: string): Promise<string | undefined>;
export declare function probeOrcaHooks({ env, home, profile, entry, bootMs, baselines }: ProbeOptions): Promise<{
    version: string | undefined;
    hooks: string | undefined;
    protocolVersion: string | undefined;
    matched: boolean;
    install: string | undefined;
    configured: boolean;
    readable: boolean;
    stop: boolean;
    script: string;
    changed: boolean;
    orca: boolean;
    pane: boolean;
    endpoint: boolean;
    loaded: boolean;
    bound: boolean;
    orcaHooksActive: boolean;
} | undefined>;
export declare function readOrcaHooks(ctx: Context, env?: NodeJS.ProcessEnv, home?: string, bootMs?: number): Promise<{
    version: string | undefined;
    hooks: string | undefined;
    protocolVersion: string | undefined;
    matched: boolean;
    install: string | undefined;
    configured: boolean;
    readable: boolean;
    stop: boolean;
    script: string;
    changed: boolean;
    orca: boolean;
    pane: boolean;
    endpoint: boolean;
    loaded: boolean;
    bound: boolean;
    orcaHooksActive: boolean;
} | undefined>;
export {};
