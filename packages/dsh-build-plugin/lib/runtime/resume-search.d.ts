import type { Context } from '@deepseek-ai/cordis';
import type { SessionId } from '@deepseek-ai/dsh-session';
export type SearchSnapshot = {
    items: {
        sessionId: string;
        snippet: string;
    }[];
    building?: boolean;
    error?: string;
};
export declare function streamResumeSearch(ctx: Context, query: string, includeSessionIds: SessionId[], incompleteScope: boolean, signal: AbortSignal, publish: (snapshot: SearchSnapshot) => void): Promise<void>;
