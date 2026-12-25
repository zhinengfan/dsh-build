import { name } from '../identity.js';
import { captureConsoleWrites } from './console-capture.js';
import type { RuntimeState } from './state.js';

export function installConsoleCapture(state: RuntimeState): void {
  if (state.consoleCapture != null) return;
  state.consoleCapture = captureConsoleWrites({ label: name });
}

/** 终端所有权归还后恢复 console（幂等；未装过为 no-op）。 */
export function releaseConsoleCapture(state: RuntimeState): void {
  const capture = state.consoleCapture;
  state.consoleCapture = null;
  capture?.release();
}
