import type { Context } from '@deepseek-ai/cordis';
import type { SettingsPathOp } from '@deepseek-ai/dsh-settings';
/** The caller supplies a fixed namespace and its public, top-level fields. Never accept a form from the UI. */
export interface ProfileForm<T extends object> {
    ns: string;
    fields: {
        [K in keyof T]-?: (value: unknown) => boolean;
    };
}
export interface ProfileEntry<T extends object> {
    profile: string;
    ns: string;
    revision?: number;
    access: 'available' | 'missing' | 'denied' | 'unknown';
    reason?: string;
    user: Partial<T>;
    base: Partial<T>;
    value: Partial<T>;
}
/** Missing key = leave alone. Null = restore inheritance with a path unset. */
export type ProfileEdit<T extends object> = {
    [K in keyof T]?: T[K] | null;
};
export interface ProfileResult<T extends object> {
    status: 'missing' | 'denied' | 'conflict' | 'unknown' | 'saved';
    current: ProfileEntry<T>;
    fields: string[];
    /** Machine-readable host rejection, independent of the localized detail. */
    code?: string;
    reason?: string;
    saved: boolean;
    effective: boolean;
}
export declare function settingsFailure(error: unknown): {
    code: string;
    access: "unknown" | "missing" | "denied";
    reason: string;
};
/** Take one redacted reading for related forms. Only the allowlisted fields leave this closure. */
export declare function describeProfile(ctx: Context): {
    profile: string;
    entry<T extends object>(form: ProfileForm<T>): ProfileEntry<T>;
};
export declare function profileOps<T extends object>(form: ProfileForm<T>, entry: ProfileEntry<T>, changes: ProfileEdit<T>): SettingsPathOp[];
export declare function verifyProfileEdit<T extends object>(current: ProfileEntry<T>, edit: ProfileEdit<T>): {
    saved: boolean;
    effective: boolean;
};
