import type { Context } from '@deepseek-ai/cordis';
import type { ModelSelection } from '@deepseek-ai/dsh-agent';
import { type LlmConfigurableProvider, type LlmModelInfo } from '@deepseek-ai/dsh-llm';
export type ModelIssue = 'removed' | 'unauthorized' | 'unavailable' | 'effort';
export type Capability = 'supported' | 'unsupported' | 'unknown';
export type Effort = {
    id: string;
    name: string;
    description?: string;
};
export type RouteInfo = {
    capability: Capability;
    efforts: Effort[];
    defaultEffort?: string;
    issue?: ModelIssue;
};
type ProviderModels = {
    provider: string;
    models: readonly LlmModelInfo[];
    issue?: ModelIssue;
    listed: readonly {
        id: string;
    }[] | null;
};
export declare function modelIssue(error: unknown): ModelIssue;
export declare function issueMessage(issue: ModelIssue, model: string): string;
/** Exact adapter metadata also drives attachment admission. Missing modalities convey no capability. */
export declare function resolveRouteInfo(ctx: Context, provider: string, model: string, signal?: AbortSignal): Promise<RouteInfo>;
export declare function resolveCapability(ctx: Context, provider: string, model: string): Promise<Capability>;
export declare function modelDirectory(ctx: Context): {
    id: string;
    route: LlmConfigurableProvider | undefined;
}[];
type Provider = ReturnType<typeof modelDirectory>[number];
export declare function listProviderModels(ctx: Context, { id: provider, route }: Provider): Promise<ProviderModels>;
/**
 * RC.2 listModels has no signal and an adapter can also ignore a supplied signal.
 * Detach obsolete reads from the command or submit lane. Never race a write.
 */
export declare function waitForModelRead<T>(work: Promise<T>, signal?: AbortSignal): Promise<T>;
/** A route can resolve even after it disappeared from the advertised catalog. Check both. */
export declare function readSelectableRoute(ctx: Context, provider: string, model: string, signal?: AbortSignal): Promise<RouteInfo>;
/** A provider notification replaces only that provider's work. Concurrent changes to other
 * providers remain part of the next complete frame, even if their reads are still pending. */
export declare class ModelCatalog {
    private reads;
    read(ctx: Context, changed?: string | null): Promise<{
        provider: string;
        issue: ModelIssue | undefined;
        listed: readonly {
            id: string;
        }[] | null;
        models: {
            capability: Capability;
            efforts: Effort[];
            defaultEffort?: string;
            issue?: ModelIssue;
            description?: string | undefined;
            provider: string;
            id: string;
            name: string;
        }[];
    }[]>;
    /** Share the current provider read with the composer. An aborted panel no longer owns it. */
    capability(provider: string, model: string): Promise<Capability | undefined>;
    close(): void;
}
export declare function currentDefault(ctx: Context): Readonly<ModelSelection> | undefined;
/** The editor removes an override when the complete selection equals its inherited base. */
export declare function confirmedDefault(ctx: Context, selected: ModelSelection): boolean;
export {};
