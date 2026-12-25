import { name } from '../identity.js';
import { captureConsoleWrites } from './console-capture.js';
export function installConsoleCapture(state) {
    if (state.consoleCapture != null)
        return;
    state.consoleCapture = captureConsoleWrites({ label: name });
}
/** 终端所有权归还后恢复 console（幂等；未装过为 no-op）。 */
export function releaseConsoleCapture(state) {
    const capture = state.consoleCapture;
    state.consoleCapture = null;
    capture?.release();
}
//# sourceMappingURL=diagnostics.js.map