import type { Logger } from '@deepseek-ai/cordis';
import type { NativeBinding } from './types.js';
export declare function expectedArtifactName(): string;
export declare function findNativeArtifact(dir: string): string | null;
export declare function loadNativeBinding(logger: Logger): NativeBinding | null;
