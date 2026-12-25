import { createRequire } from 'node:module';
import { lstatSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { Logger } from '@deepseek-ai/cordis';
import type { NativeBinding } from './types.js';

export function expectedArtifactName(): string {
  return `dsh_build_tui.${process.platform}-${process.arch}.node`;
}

export function findNativeArtifact(dir: string): string | null {
  const file = join(dir, expectedArtifactName());
  try {
    return lstatSync(dir).isDirectory() && lstatSync(file).isFile() ? file : null;
  } catch {
    return null;
  }
}

export function loadNativeBinding(logger: Logger): NativeBinding | null {
  const artifact = findNativeArtifact(fileURLToPath(new URL('../native', import.meta.url)));
  const label = `native/${expectedArtifactName()}`;
  if (!artifact) {
    logger.error(`[dsh-build-tui] Missing native binding: ${label}`);
    return null;
  }
  try {
    const mod = createRequire(import.meta.url)(artifact) as Record<string, unknown>;
    for (const fn of ['startTui', 'pushEvents', 'dispose']) {
      if (typeof mod[fn] !== 'function') {
        logger.error(`[dsh-build-tui] ${label} is missing ${fn}()`);
        return null;
      }
    }
    logger.info(`[dsh-build-tui] Loaded ${label}`);
    return mod as unknown as NativeBinding;
  } catch {
    logger.error(`[dsh-build-tui] Failed to load ${label}. Check architecture and signature.`);
    return null;
  }
}
