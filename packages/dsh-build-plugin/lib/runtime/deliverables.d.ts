import type { Context } from '@deepseek-ai/cordis';
import type { SessionEvent } from '@deepseek-ai/dsh-session';
import type { PluginConfig } from '../types.js';
type PresentedFile = {
    path: string;
    description?: string;
};
/** The preset owns present. An Agent restriction covers both native and PTC calls. */
export declare function bindPresentSetting(ctx: Context, config: PluginConfig): void;
/** One visible file per path in the finished turn, using its latest declaration. */
export declare function presentedFiles(events: readonly SessionEvent[], turn: number): PresentedFile[];
export {};
