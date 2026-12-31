import type { Context, Logger } from '@deepseek-ai/cordis';
import { type RuntimeState } from './state.js';
export declare function releasingSession(state: RuntimeState, sessionId: string): boolean;
export declare function showReleasedWindow(ctx: Context, state: RuntimeState, logger: Logger, background?: string): void;
/** One subscription for the entire plugin, including hidden drawers. The
 * workspace owns the deadline and the deletion verdict. We return only
 * the result of releasing our intersection, even when that result is late. */
export declare function bindSessionRelease(ctx: Context, state: RuntimeState, logger: Logger): void;
