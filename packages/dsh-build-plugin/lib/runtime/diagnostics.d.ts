import type { RuntimeState } from './state.js';
export declare function installConsoleCapture(state: RuntimeState): void;
/** 终端所有权归还后恢复 console（幂等；未装过为 no-op）。 */
export declare function releaseConsoleCapture(state: RuntimeState): void;
