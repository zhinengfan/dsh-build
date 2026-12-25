import z from '@deepseek-ai/schemastery';
export const THEME_OPTIONS = [
    'catppuccin',
    'default-dark',
    'gruvbox',
    'nord',
    'tokyo-night',
    'solarized',
    'terminal',
];
export const DEFAULT_THEME = 'catppuccin';
export const ThemeSettingSchema = z.union(THEME_OPTIONS.map(value => z.const(value)));
export function normalizeThemeSetting(value) {
    return THEME_OPTIONS.find(theme => theme === value);
}
//# sourceMappingURL=theme.js.map