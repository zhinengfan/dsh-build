import { type ThemeSetting } from "./theme.js";
export { WORKSPACE_SETTINGS_FILE } from './workspace-file.js';
import type { JobOutputThrottleSetting, SessionStartupSetting, StartupModeSetting, VisibilityPatch } from './schema.js';
import type { DisplayLayer, StatusLayer } from './scopes.js';
import type { LanguageSetting } from './language.js';
/** The canonical top-level namespace key for the workspace section. */
export declare const WORKSPACE_NAMESPACE = "dsh-build-workspace";
/** 一次读到的 workspace 设置（display/status 段 + language + startupMode +
 * sessionStartup + legacy flat 键）。 */
export interface WorkspaceSettings {
    display?: DisplayLayer;
    status?: StatusLayer;
    language?: LanguageSetting;
    theme?: ThemeSetting;
    startupMode?: StartupModeSetting;
    /** 会话启动行为（claim/new）。 */
    sessionStartup?: SessionStartupSetting;
    /** 后台任务输出通知节流（off|1s|3s|10s）。 */
    jobOutputThrottle?: JobOutputThrottleSetting;
    legacy?: VisibilityPatch;
}
/** 读取一个 section（namespace 段优先，flat 兜底），归一化为三块。 */
export declare function normalizeWorkspaceSection(section: unknown): WorkspaceSettings;
/**
 * Locate and read the workspace overlay for one session cwd. Returns the
 * declared display/status/legacy settings, or null when absent/unreadable/
 * unparseable (the layer is empty).
 */
export declare function loadWorkspaceSettings(cwd: string | undefined): WorkspaceSettings | null;
export declare function readWorkspaceSettings(cwd: string | undefined): WorkspaceSettings | null;
/** Phase 1 兼容：只读 flat visibility patch（namespace 优先）。 */
export declare function loadWorkspaceOverlay(cwd: string | undefined): VisibilityPatch | null;
export declare function readWorkspaceSection(file: string): Record<string, unknown>;
export declare function workspaceSettingsPath(cwd: string | undefined): string;
export declare function updateWorkspaceSection(file: string, update: (section: Record<string, unknown>) => object | undefined): Promise<void>;
export declare function loadWorkspaceLanguage(cwd: string | undefined): LanguageSetting | null;
