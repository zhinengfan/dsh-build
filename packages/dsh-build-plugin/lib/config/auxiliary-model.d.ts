import type { Context } from '@deepseek-ai/cordis';
import type { AuxiliaryTaskPreference } from '@deepseek-ai/dsh-auxiliary-model/types';
import { type ProfileEntry, type ProfileForm } from './profile-settings.js';
import { type RuntimeState } from '../runtime/state.js';
import type { ModelCatalog, ModelIssue } from '../runtime/model-catalog.js';
type Route = {
    provider: string;
    model: string;
};
type Source = NonNullable<AuxiliaryTaskPreference['model']> | 'automatic';
export type Preference = {
    model?: Source;
    reasoningEffort?: string;
};
export type AuxiliaryDraft = {
    model: Source | null;
    reasoningEffort: string | null;
};
type Groups = Awaited<ReturnType<ModelCatalog['read']>>;
declare const builtins: {
    readonly 'session-title': {
        readonly defaultModel: "auxiliary";
        readonly defaultEffort: "lowest";
    };
    readonly translation: {
        readonly defaultModel: "auxiliary";
        readonly defaultEffort: "lowest";
    };
    readonly 'timeline-report': {
        readonly defaultModel: "auxiliary";
        readonly defaultEffort: "inherit";
    };
    readonly 'auto-review': {
        readonly defaultModel: "primary";
        readonly defaultEffort: "inherit";
    };
};
type TaskId = keyof typeof builtins;
export type AuxiliaryId = 'shared' | TaskId;
export declare function auxiliaryForm(id: AuxiliaryId): ProfileForm<Preference>;
interface Model extends Route {
    efforts: string[];
    defaultEffort?: string;
    issue?: ModelIssue;
}
interface Resolution {
    source: Source;
    route?: Route;
    policy: 'lowest' | 'inherit' | 'default' | 'explicit';
    effort?: string;
    ignoredEffort?: string;
    issue?: ModelIssue;
}
export declare function readAuxiliary(ctx: Context, state: RuntimeState, groups: Groups | undefined): {
    rows: {
        actual: Resolution;
        sources: {
            model: Source | null;
            source: Source;
            route: Route | undefined;
            issue: ModelIssue | undefined;
        }[];
        id: AuxiliaryId;
        entry: ProfileEntry<Preference>;
        registered?: boolean;
        enabled?: boolean;
        mode?: string;
        defaultModel: "primary" | "auxiliary" | "automatic";
        defaultEffort: "lowest" | "inherit";
    }[];
    primary?: Route;
    automatic: Route | "primary" | null;
    models: Model[];
    failures: {
        provider: string;
        issue: ModelIssue;
    }[];
    unavailable: boolean;
    profile: string;
};
export type AuxiliaryView = ReturnType<typeof readAuxiliary>;
export declare function previewAuxiliary(view: AuxiliaryView, id: string, draft: AuxiliaryDraft): {
    id: AuxiliaryId;
    draft: AuxiliaryDraft;
    next: Resolution;
    affected: {
        id: "session-title" | "translation" | "timeline-report" | "auto-review";
        registered: boolean | undefined;
        enabled: boolean | undefined;
        before: Resolution;
        after: Resolution;
    }[];
    crossProvider: boolean;
};
export {};
