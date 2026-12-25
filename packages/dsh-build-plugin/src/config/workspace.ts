import { normalizeThemeSetting, type ThemeSetting } from "./theme.js";
import { join } from 'node:path';
import { readWorkspaceFile, WORKSPACE_SETTINGS_FILE, writeWorkspaceSettings } from './workspace-file.js';
export { WORKSPACE_SETTINGS_FILE } from './workspace-file.js';
import { parse, stringify } from 'yaml';

import { normalizeDisplaySection, normalizeStatusSection } from './schema.js';
import { normalizeVisibilityPatch } from './schema.js';
import {
  normalizeJobOutputThrottleSection,
  normalizeStartupModeSection,
  normalizeSessionStartupSection,
} from './schema.js';
import type {
  JobOutputThrottleSetting,
  SessionStartupSetting,
  StartupModeSetting,
  VisibilityPatch,
} from './schema.js';
import type { DisplayLayer, StatusLayer } from './scopes.js';
import { LANGUAGE_OPTIONS } from './language.js';
import type { LanguageSetting } from './language.js';

/** The canonical top-level namespace key for the workspace section. */
export const WORKSPACE_NAMESPACE = 'dsh-build-workspace';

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

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

/** 读取一个 section（namespace 段优先，flat 兜底），归一化为三块。 */
export function normalizeWorkspaceSection(section: unknown): WorkspaceSettings {
  const result: WorkspaceSettings = {};
  if (!isPlainObject(section)) return result;
  const legacy = normalizeVisibilityPatch(section);
  if (Object.keys(legacy).length > 0) result.legacy = legacy;
  const display = normalizeDisplaySection(section.display);
  if (Object.keys(display).length > 0) result.display = display;
  const status = normalizeStatusSection(section.status);
  if (Object.keys(status).length > 0) result.status = status;
  // language 设置（system|zh|en；非法值安全忽略）。
  if (
    typeof section.language === 'string' &&
    (LANGUAGE_OPTIONS as readonly string[]).includes(section.language)
  ) {
    result.language = section.language as LanguageSetting;
  }
  // 启动模式设置（fullscreen|minimal|remember；非法值
  // 安全忽略）。
  const theme = normalizeThemeSetting(section.theme);
  if (theme !== undefined) result.theme = theme;
  const startupMode = normalizeStartupModeSection(section.startupMode);
  if (startupMode.startupMode !== undefined) {
    result.startupMode = startupMode.startupMode;
  }
  // 会话启动行为（claim|new；非法值安全忽略）。
  const sessionStartup = normalizeSessionStartupSection(section.sessionStartup);
  if (sessionStartup.sessionStartup !== undefined) {
    result.sessionStartup = sessionStartup.sessionStartup;
  }
  // 后台任务输出通知节流（off|1s|3s|10s；非法值安全忽略）。
  const jobOutputThrottle = normalizeJobOutputThrottleSection(section.jobOutputThrottle);
  if (jobOutputThrottle.jobOutputThrottle !== undefined) {
    result.jobOutputThrottle = jobOutputThrottle.jobOutputThrottle;
  }
  return result;
}

/**
 * Locate and read the workspace overlay for one session cwd. Returns the
 * declared display/status/legacy settings, or null when absent/unreadable/
 * unparseable (the layer is empty).
 */
export function loadWorkspaceSettings(cwd: string | undefined): WorkspaceSettings | null {
  try {
    return readWorkspaceSettings(cwd);
  } catch {
    return null;
  }
}

export function readWorkspaceSettings(cwd: string | undefined): WorkspaceSettings | null {
  if (!cwd) return null;
  const document = readDocument(workspaceSettingsPath(cwd));
  return document === undefined ? null : normalizeWorkspaceSection(sectionOf(document));
}

/** Phase 1 兼容：只读 flat visibility patch（namespace 优先）。 */
export function loadWorkspaceOverlay(cwd: string | undefined): VisibilityPatch | null {
  const settings = loadWorkspaceSettings(cwd);
  return settings?.legacy ?? null;
}


function readDocument(file: string): Record<string, unknown> | undefined {
  return parseDocument(readWorkspaceFile(file));
}

function parseDocument(source: string | undefined): Record<string, unknown> | undefined {
  if (source === undefined) return undefined;
  const document: unknown = parse(source);
  if (!isPlainObject(document)) throw new Error("Project settings must be a YAML mapping");
  return document;
}

function sectionOf(document: Record<string, unknown>): Record<string, unknown> {
  const section = document[WORKSPACE_NAMESPACE] ?? document;
  if (!isPlainObject(section)) throw new Error("Project settings namespace must be a YAML mapping");
  return section;
}

export function readWorkspaceSection(file: string): Record<string, unknown> {
  const document = readDocument(file);
  return document === undefined ? {} : sectionOf(document);
}

export function workspaceSettingsPath(cwd: string | undefined): string {
  if (!cwd) throw new Error("Project settings require a session working directory");
  return join(cwd, ".dsh-build", WORKSPACE_SETTINGS_FILE);
}

export async function updateWorkspaceSection(
  file: string,
  update: (section: Record<string, unknown>) => object | undefined,
): Promise<void> {
  await writeWorkspaceSettings(file, (source) => {
    const existing = parseDocument(source);
    const document = existing ?? { [WORKSPACE_NAMESPACE]: {} };
    const section = sectionOf(document);
    const changes = update(section);
    if (changes === undefined) return;
    Object.assign(section, changes);
    return stringify(document);
  });
}

export function loadWorkspaceLanguage(cwd: string | undefined): LanguageSetting | null {
  return loadWorkspaceSettings(cwd)?.language ?? null;
}
