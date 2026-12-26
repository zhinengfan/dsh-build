import type { Logger } from '@deepseek-ai/cordis';
import type { NativeBinding } from './types.js';
type NativeArch = 'arm64' | 'x64';
type NativeTarget = `darwin-${NativeArch}` | `linux-${NativeArch}-gnu`;
type NativeErrorCode = 'E_NATIVE_UNSUPPORTED' | 'E_NATIVE_LIBC' | 'E_NATIVE_NOT_SHIPPED' | 'E_NATIVE_MISSING' | 'E_NATIVE_UNSAFE' | 'E_NATIVE_DLOPEN' | 'E_NATIVE_EXPORTS';
export declare class NativeLoadError extends Error {
    readonly code: NativeErrorCode;
    constructor(code: NativeErrorCode, target: string, reason: string);
}
export declare function resolveNativeTarget({ platform, arch, glibcVersionRuntime }: {
    platform: string;
    arch: string;
    glibcVersionRuntime?: unknown;
}): NativeTarget;
export declare function expectedArtifactName(target?: NativeTarget): string;
export declare function findNativeArtifact(dir: string, target?: NativeTarget): string;
export declare function loadNativeBinding(logger: Pick<Logger, 'info'>): NativeBinding;
export {};
