// The project's npm lock owns the CLI and the packages loaded by its process.
import { realpathSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

export function resolveHostInstall() {
  return realpathSync(fileURLToPath(new URL('../host/node_modules/@deepseek-ai/dsh', import.meta.url)));
}
