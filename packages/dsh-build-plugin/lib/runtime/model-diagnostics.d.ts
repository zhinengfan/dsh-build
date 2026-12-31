import type { SessionEvent } from '@deepseek-ai/dsh-session';
import type { JsonValue } from '../types.js';
type Fields = Record<string, JsonValue>;
type Settlement = Extract<SessionEvent, {
    type: 'assistant/message' | 'assistant/attempt';
}>;
export declare const diagnosticLimit: number;
export declare function sensitiveDiagnostic(text: string): boolean;
export declare function diagnosticText(text: string): string;
export declare function failureFacts(value: unknown): Fields;
export declare function settlementFacts({ data }: Settlement): Fields;
/** The launcher can fail before the interactive login surface exists. */
export declare function startupDiagnostic(error: unknown, profile?: string): string;
export {};
