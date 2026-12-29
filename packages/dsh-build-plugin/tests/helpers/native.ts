import { createRequire } from 'node:module';
import { connectNative, type NativeAddon } from '../../src/native.js';
import type { NativeBinding, PresentationEvent } from '../../src/types.js';

type TestAddon = NativeAddon & {
  testTurnEnds(events: PresentationEvent[], history: boolean): unknown;
};

export function loadRawAddon(): TestAddon {
  const addon = createRequire(import.meta.url)('../../tui.node') as TestAddon & {
    startTuiHeadless: NativeAddon['startTui'];
  };
  return { ...addon, startTui: addon.startTuiHeadless };
}

export function loadAddon(): NativeBinding {
  return connectNative(loadRawAddon(), 'headless');
}
