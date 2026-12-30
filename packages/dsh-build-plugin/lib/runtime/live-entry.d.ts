import type { AgentHandle } from '@deepseek-ai/dsh-agent';
import { type LiveSessionEntry, type RuntimeState } from './state.js';
/**
 * 条目死亡的全量拆除。`clear` 区分既有合同：fork/rewind 与退出（true）结清
 * 挂起审批/提问；切换失败目标（false）零 clear/零 resolve。观察面与存活面
 * 是同一份实现的两段，不再维护四份近似列表。
 */
export declare function disposeEntrySurfaces(entry: LiveSessionEntry, opts: {
    clear: boolean;
}): string[];
/** 摘除一个已完成拆除的条目登记；当前窗口选择器同步悬空。 */
export declare function dropLiveEntry(state: RuntimeState, entry: LiveSessionEntry): void;
/** Fork/rewind 老路径：句柄死亡的全量拆除（带 clear）。 */
export declare function disposeChatBindings(state: RuntimeState): string[];
/** 保活切换的失败目标清理：同量拆、零 clear/零 resolve（6 中间态防线；
 * mutation 3 钉在此处）。 */
export declare function disposeChatWindowForSwitch(state: RuntimeState): string[];
export declare function disposeLiveEntry(state: RuntimeState, entry: LiveSessionEntry, opts: {
    clear: boolean;
}): string[];
/** 窗口判定：该条目当前是否是被投影到屏幕的会话窗口（batcher sink 的投递
 * 门、后台路径的镜像锁步门都以此为准 —— 表驱动，无第二状态源）。 */
export declare function isWindowEntry(state: RuntimeState, entry: LiveSessionEntry): boolean;
/** 取得（或登记）该句柄的活会话表条目。同 id 旧条目句柄不一致 = 外部已把
 * 该会话 resume 成了新句柄（宿主同 id 冲突会抛错，此态只可能来自旧条目句
 * 柄已死）—— best-effort 拆旧表面后让位新句柄。 */
export declare function ensureLiveEntry(state: RuntimeState, handle: AgentHandle): LiveSessionEntry;
/**
 * 卸下条目的观察面（切走 = unbind；一切向当前屏幕投递的面
 * 在这里断开），存活面（listener/stream watch/桥/快照定时器/batcher/折卷
 * projector）原样留驻。条目是当前窗口时同时清掉平面镜像（窗口悬空直到下
 * 一次 bind）。切走零 `clear`、零 resolve（6 中间态防线； 全量
 * 归属合同钉在）。
 *
 * 切换修复：命令注册随 unbind 拆除（重绑时 `enterChat` 重装）。命令
 * 注册是窗口观察面而非存活面 —— 宿主 commands registry 是进程级单例，同名
 * 命令只允许一份 live 注册；切走不拆会让下一个冷目标 `enterChat` 的
 * install 撞上 dsh-commands 重复注册（canonical smoke 实证：
 * `command "exit" is already registered` → 每次切换整场回滚）。桥对象与
 * 其余存活面照旧随条目留驻。
 */
export declare function unbindChatWindow(state: RuntimeState, entry: LiveSessionEntry): string[];
