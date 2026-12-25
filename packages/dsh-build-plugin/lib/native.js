import { createRequire } from 'node:module';
import { lstatSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
export function expectedArtifactName() {
    return `dsh_build_tui.${process.platform}-${process.arch}.node`;
}
export function findNativeArtifact(dir) {
    const file = join(dir, expectedArtifactName());
    try {
        return lstatSync(dir).isDirectory() && lstatSync(file).isFile() ? file : null;
    }
    catch {
        return null;
    }
}
export function loadNativeBinding(logger) {
    const artifact = findNativeArtifact(fileURLToPath(new URL('../native', import.meta.url)));
    const label = `native/${expectedArtifactName()}`;
    if (!artifact) {
        logger.error(`[dsh-build-tui] Missing native binding: ${label}`);
        return null;
    }
    try {
        const mod = createRequire(import.meta.url)(artifact);
        for (const fn of ['startTui', 'pushEvents', 'dispose']) {
            if (typeof mod[fn] !== 'function') {
                logger.error(`[dsh-build-tui] ${label} is missing ${fn}()`);
                return null;
            }
        }
        logger.info(`[dsh-build-tui] Loaded ${label}`);
        return mod;
    }
    catch {
        logger.error(`[dsh-build-tui] Failed to load ${label}. Check architecture and signature.`);
        return null;
    }
}
//# sourceMappingURL=native.js.map