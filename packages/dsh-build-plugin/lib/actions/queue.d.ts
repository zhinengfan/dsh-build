import type { Logger } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { type TuiAction } from '../types.js';
import type { RuntimeState } from '../runtime/state.js';
export declare function handleQueueRowAction(state: RuntimeState, action: TuiAction): boolean;
export declare function handleQueueBulkAction(state: RuntimeState, logger: Logger, action: TuiAction): boolean;
export declare function handleCancelAction(state: RuntimeState, logger: Logger, action: TuiAction, agent: Agent | null): boolean;
