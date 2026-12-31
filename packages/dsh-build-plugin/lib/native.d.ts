import type { Logger } from '@deepseek-ai/cordis';
import type { BoundWindow, NativeBinding, PresentationEvent } from './types.js';
type NativeArch = 'arm64' | 'x64';
type NativeTarget = `darwin-${NativeArch}` | `linux-${NativeArch}-gnu`;
type NativeErrorCode = 'E_NATIVE_UNSUPPORTED' | 'E_NATIVE_LIBC' | 'E_NATIVE_NOT_SHIPPED' | 'E_NATIVE_MISSING' | 'E_NATIVE_UNSAFE' | 'E_NATIVE_DLOPEN' | 'E_NATIVE_EXPORTS' | 'E_NATIVE_PROTOCOL';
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
export declare const BRIDGE_PROTOCOL_VERSION = 1;
export type NativeAddon = Omit<NativeBinding, 'startTui' | 'pushEvents'> & {
    bridgeProtocolVersion(): number;
    startTui(options: Parameters<NativeBinding['startTui']>[0] & {
        protocolVersion: number;
    }): void;
    pushEvents(events: PresentationEvent[], frame: {
        protocolVersion: number;
        frameNo: number;
        target: BoundWindow;
    }): void;
};
/** Validate the addon before boot opens any host session. Advance the local
 * cursor only after the native side has accepted the whole frame. */
export declare function connectNative(binding: unknown, target: string): NativeBinding;
export declare function loadNativeBinding(logger: Pick<Logger, 'info'>): NativeBinding;
export {};
