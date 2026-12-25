import z from '@deepseek-ai/schemastery';

export const THEME_OPTIONS = [
  'catppuccin',
  'default-dark',
  'gruvbox',
  'nord',
  'tokyo-night',
  'solarized',
  'terminal',
] as const;

export type ThemeSetting = typeof THEME_OPTIONS[number];
export const DEFAULT_THEME: ThemeSetting = 'catppuccin';
export const ThemeSettingSchema = z.union(THEME_OPTIONS.map(value => z.const(value)));

export function normalizeThemeSetting(value: unknown): ThemeSetting | undefined {
  return THEME_OPTIONS.find(theme => theme === value);
}
