import type { Context } from '@deepseek-ai/cordis';
import type { ExitDrafts } from '../types.js';
import { type LeaveReason } from './resume-guard.js';
import { type RuntimeState } from './state.js';
/** Read all owners synchronously so no event can split the decision and
 * the freeze. A retained source needs only its volatile edits and queue. */
export declare function inspectLeave(ctx: Context, state: RuntimeState, reason: LeaveReason, id?: string, local?: ExitDrafts): import("./resume-guard.js").LeaveDecision;
