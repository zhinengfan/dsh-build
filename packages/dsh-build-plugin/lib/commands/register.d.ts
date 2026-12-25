import type { Agent } from '@deepseek-ai/dsh-agent';
import type { PresentationEvent } from '../types.js';
import { type CommandBridgeOptions, type CommandRuntimeLike } from './catalog.js';
export declare function registerTuiCommands(registerCommand: (definition: Parameters<CommandRuntimeLike['register']>[0]) => void, agent: Agent, options: CommandBridgeOptions | null, cwd: () => string, onExit: () => void, pushControl: (event: PresentationEvent) => void, pushLoginListing: (event: PresentationEvent, mode?: 'login' | 'logout') => void): void;
