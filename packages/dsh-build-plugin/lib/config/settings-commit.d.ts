import { deliveryToken } from '../runtime/session-transition.js';
import { type RuntimeState } from '../runtime/state.js';
import type { ConfigStore, DisplayLayer, ScalarSettingsPatch, ScopeId, StatusLayer } from './scopes.js';
export type SettingsPatch = ScalarSettingsPatch & {
    display?: DisplayLayer;
    status?: StatusLayer;
};
export type SettingsIntent = {
    sessionId: string;
    generation: number;
    requestId: string;
    scope: ScopeId;
    patch: SettingsPatch;
    baseline?: Record<string, unknown>;
    batch?: {
        destination?: SettingsDestination;
        confirmed?: FieldChange[];
        adopted?: FieldChange[];
        preserveSession: ReadonlySet<string>;
        baselines?: ReadonlyMap<string, Record<string, unknown>>;
        unverified?: Map<string, UnverifiedWrite>;
    };
};
export type SettingsSettlement = {
    saved: SettingsPatch;
    unconfirmed: boolean;
    unverified?: SettingsPatch;
    pending?: true;
    error?: unknown;
};
export type UnverifiedWrite = {
    target: boolean | string;
    baseline: Record<string, unknown>;
};
type SurfaceToken = ReturnType<typeof deliveryToken>;
type Report = (result: SettingsSettlement, token: SurfaceToken) => void;
export declare function settingsWritePending(store: ConfigStore): boolean;
type AppearanceView = 'display' | 'status';
export declare function settingsViewRevision(store: ConfigStore, view: AppearanceView, refresh?: boolean): number | undefined;
export declare function isSettingsConflict(error: unknown): boolean;
export declare function settingsSurfaceToken(state: RuntimeState, address: Pick<SettingsIntent, 'sessionId' | 'generation' | 'requestId'>): SurfaceToken | null;
type Section = Record<string, unknown>;
export type FieldChange = {
    key: string;
    before: Section;
    after: Section;
};
type SettingsDestination = ReturnType<typeof bindSettingsDestination>;
export declare function bindSettingsDestination(store: ConfigStore, scope: ScopeId): {
    store: ConfigStore;
    key: string | import("./scopes.js").UserSettingsScopeLike | ConfigStore;
    path: string;
    user: import("./scopes.js").UserSettingsScopeLike | null;
};
export declare function advanceBaseline(section: Section, changes: readonly FieldChange[]): Section;
export declare function commitSettings(state: RuntimeState, intent: SettingsIntent, token: SurfaceToken, report: Report, waitMs?: number): void;
export {};
