import z from '@deepseek-ai/schemastery';
export declare const THEME_OPTIONS: readonly ["catppuccin", "default-dark", "gruvbox", "nord", "tokyo-night", "solarized", "terminal"];
export type ThemeSetting = typeof THEME_OPTIONS[number];
export declare const DEFAULT_THEME: ThemeSetting;
export declare const ThemeSettingSchema: z<"catppuccin" | "default-dark" | "gruvbox" | "nord" | "tokyo-night" | "solarized" | "terminal", "catppuccin" | "default-dark" | "gruvbox" | "nord" | "tokyo-night" | "solarized" | "terminal", "plain">;
export declare function normalizeThemeSetting(value: unknown): ThemeSetting | undefined;
