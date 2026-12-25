import { createRequire } from 'node:module';
import type { NativeBinding } from '../../src/types.js';

export function loadAddon(): NativeBinding {
  const addon = createRequire(import.meta.url)('../../tui.node') as NativeBinding & {
    startTuiHeadless: NativeBinding['startTui'];
  };
  return { ...addon, startTui: addon.startTuiHeadless };
}
