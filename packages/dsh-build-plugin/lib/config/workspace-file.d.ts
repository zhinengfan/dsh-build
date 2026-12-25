export declare const WORKSPACE_SETTINGS_FILE = "settings.yaml";
export declare function readWorkspaceFile(file: string): string | undefined;
export declare function writeWorkspaceSettings(file: string, edit: (source: string | undefined) => string | undefined): Promise<void>;
