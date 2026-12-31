import type { Context } from '@deepseek-ai/cordis';
import { type ProfileEdit, type ProfileEntry, type ProfileForm, type ProfileResult } from '../config/profile-settings.js';
import type { RuntimeState } from '../runtime/state.js';
import type { TuiAction } from '../types.js';
/** One confirmed edit, one guarded mutation. The caller keeps the draft until readback settles. */
export declare function saveProfileSettings<T extends object>(ctx: Context, form: ProfileForm<T>, reviewed: ProfileEntry<T>, changes: ProfileEdit<T>, options?: {
    allowed?: () => boolean;
    onPending?: (readback: ProfileResult<T>) => void;
}): Promise<ProfileResult<T>>;
export declare function handleConfigSave(ctx: Context, state: RuntimeState, action: Extract<TuiAction, {
    type: 'config-save';
}>): void;
