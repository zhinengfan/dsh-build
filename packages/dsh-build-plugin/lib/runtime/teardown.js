//! 单一有序退出链与 fatal 入口关闭。
//!
//! 所有退出入口共享同一个 teardown promise。fatal 路径先同步关闭输入。
import { createHash } from 'node:crypto';
import { Context } from '@deepseek-ai/cordis';
import { name } from '../identity.js';
import { t } from '../i18n.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { stopInlineShells } from './inline-shell.js';
import { pushControlNew } from './window-control.js';
import { releaseConsoleCapture } from './diagnostics.js';
import { disposeEntrySurfaces, dropLiveEntry } from './live-entry.js';
import { releaseResumeSnapshot, stopResumePickerWatch } from './resume-picker-runtime.js';
import { clearSessionWatermark, currentLiveEntryOf, liveTableOf, } from './state.js';
/** A fatal action arrives after Rust has returned the terminal. End ingress
 * synchronously before awaiting agent cancellation or persistence. */
export async function handleTuiFatal(ctx, state, logger, action) {
    if (state.disposed || (state.inputStopped && !state.tuiReady))
        return;
    state.tuiReady = false;
    state.inputStopped = true;
    const entry = currentLiveEntryOf(state);
    entry?.batcher?.stop();
    // Fatal must close ingress synchronously, before the teardown barrier can
    // await an in-flight bootstrap/transition.
    try {
        entry?.disposeListener?.();
    }
    catch (error) {
        logger.error(`[${name}] fatal listener dispose: ${String(error)}`);
    }
    if (entry !== null)
        entry.disposeListener = null;
    try {
        state.native?.dispose();
    }
    catch (error) {
        logger.error(`[${name}] fatal dispose: ${String(error)}`);
    }
    state.native = null;
    // Rust 已归还终端所有权：先把 console 归还给进程，下面这行 fatal 才可见。
    releaseConsoleCapture(state);
    const line = `[dsh-build-tui] fatal (${action.values?.stage ?? 'run_tui'}/${action.values?.kind ?? 'IO'}): ${action.text}`;
    logger.error(line);
    // This is a terminal-returned failure diagnostic, never raw-mode output.
    process.stderr.write(`${line}\n`);
    await teardown(state, { kind: 'disposed' }, logger);
    const exit = ctx.get('appExit');
    if (typeof exit === 'function' && !state.exitRequested) {
        state.exitRequested = true;
        exit(1);
    }
}
/**
 * Every session this process still owns: the store's live entries (the
 * authoritative enumeration, including fork children and sessions the window
 * table no longer mirrors) unioned with the current window and the live table.
 * `proven` is false when that enumeration cannot be trusted; a non-empty
 * process state then cannot claim complete flush coverage.
 */
function teardownSessions(state) {
    const store = state.sessions;
    const byId = new Map();
    let proven = true;
    let reason = '';
    if (store === null) {
        // Legal empty composition: no session store means no agent could exist.
        proven = false;
        reason = 'session store unavailable';
    }
    else if (typeof store.list !== 'function') {
        proven = false;
        reason = 'session store cannot enumerate live sessions';
    }
    else {
        try {
            for (const session of store.list())
                byId.set(String(session.id), session);
        }
        catch (error) {
            proven = false;
            reason = `session store list failed: ${error instanceof Error ? error.message : String(error)}`;
        }
    }
    for (const entry of liveTableOf(state).values())
        byId.set(entry.sessionId, entry.session);
    if (store === null && byId.size === 0)
        proven = true;
    return { sessions: [...byId.values()], proven, reason };
}
// Edits preserve the row ID. Bind confirmation to the current text and
// attachment references without retaining their contents in the key.
function queueSignature(items) {
    const hash = createHash('sha256');
    for (const item of items)
        hash.update(JSON.stringify([item.id, item.content, item.text]));
    return hash.digest('hex');
}
export function confirmQuit(ctx, state, drafts = {}) {
    const losses = [];
    const keys = [];
    const add = (id, kind, items = []) => {
        losses.push(`${id} · ${t('cmd.exit.' + kind)}`);
        keys.push([id, kind, items]);
    };
    const agents = new Set(ctx.get('agents')?.list() ?? []);
    for (const entry of liveTableOf(state).values())
        agents.add(entry.handle.agent);
    for (const agent of agents) {
        if (agent.status === 'running')
            add(agent.id, 'turn');
        const inbox = agent.inbox;
        if (!inbox)
            continue;
        if (inbox.nextStep.length || inbox.nextTurn.length) {
            add(agent.id, 'queue', [queueSignature(inbox.nextStep), queueSignature(inbox.nextTurn)]);
        }
    }
    const staged = state.submitLane.snapshot();
    if (staged.length)
        add(state.activeSessionId ?? '', 'queue', [queueSignature(staged)]);
    for (const id of drafts.draftSessions ?? [])
        add(id, 'draft');
    for (const [key, run] of state.inlineShells ?? [])
        add(run.sessionId, 'shell', [key]);
    for (const id of state.userTerminal?.activeSessionIds() ?? [])
        add(id, 'terminal');
    const key = JSON.stringify([drafts.draftRevision, drafts.draftSignature, keys]);
    const now = Date.now();
    if (!losses.length || (state.quitConfirmation?.key === key && state.quitConfirmation.expires > now))
        return true;
    state.quitConfirmation = { key, expires: now + 10_000 };
    pushControlNew(state, {
        seq: RESYNC_CONTROL_SEQ, kind: 'command_result', control: true,
        payload: { outcome: 'warning', text: t('cmd.exit.cancelled', { items: losses.join(' · ') }), quitCancelled: true },
    });
    return false;
}
// The launcher handles SIGINT and SIGTERM. Its first exit code wins, so a
// hangup during /quit must wait for the same durability verdict.
export function requestHangup(state, exit) {
    if (!exit)
        return false;
    if (state.exitRequested)
        return true;
    state.exitRequested = true;
    if (state.teardownRun) {
        void state.teardownRun.then(result => exit(result.ok ? 0 : 1), () => exit(1));
    }
    else {
        exit(0);
    }
    return true;
}
export function bindHostShutdown(ctx, state, logger, exit) {
    const stop = () => teardown(state, { kind: 'disposed' }, logger);
    const shuttingDown = () => ctx[Context.root].fiber.state === 5 /* FiberState.UNLOADING */;
    // Cordis runs sibling disposers concurrently. Both this window and the
    // agent loop can close the writer. A private dependent drains before either
    // releases it, without requiring optional services to start the window.
    const scope = ctx.isolate('dshBuildWindow');
    scope.provide('dshBuildWindow', true);
    for (const service of ['agentLoop', 'sessionPersistence']) {
        scope.inject(['dshBuildWindow', service], () => () => {
            if (shuttingDown() || ctx.fiber.state === 5 /* FiberState.UNLOADING */)
                return stop();
            return state.teardownRun;
        });
    }
    const onHangup = () => {
        if (!shuttingDown())
            requestHangup(state, exit);
    };
    if (exit)
        process.on('SIGHUP', onHangup);
    const onExit = () => {
        try {
            state.native?.dispose();
        }
        catch {
            // Preserve the host's exit code even if forced terminal cleanup fails.
        }
    };
    process.once('exit', onExit);
    return () => {
        state.accountBalance?.dispose();
        return stop().finally(() => {
            // Keep catching hangups while the rest of the host drains.
            if (shuttingDown())
                return;
            process.off('SIGHUP', onHangup);
            process.off('exit', onExit);
        });
    };
}
/**
 * Plugin unload, host shutdown and TUI quit share one run. A second quit
 * cannot report a clean exit while the first teardown is still flushing.
 */
export function teardown(state, cause, logger) {
    state.disposed = true;
    state.inputStopped = true;
    return state.teardownRun ??= Promise.resolve().then(() => runTeardown(state, cause, logger)).finally(() => {
        const native = state.native;
        state.native = null;
        try {
            native?.dispose();
        }
        finally {
            releaseConsoleCapture(state);
        }
    });
}
async function stopAgentForExit(agent, cause) {
    try {
        agent.cancel(cause);
    }
    finally {
        await agent.whenIdle();
    }
}
async function runTeardown(state, cause, logger) {
    const failures = [];
    const fail = (detail) => {
        failures.push(detail);
    };
    // A throwing surface disposer must not skip the later cancel/drain/flush
    // barrier: record it as a failure and continue with the remaining surfaces.
    const safeSurface = (label, action) => {
        try {
            action();
        }
        catch (error) {
            fail(`${label} failed: ${error instanceof Error ? error.message : String(error)}`);
        }
    };
    safeSurface('stop resume', () => {
        state.resumeSearch?.controller.abort();
        releaseResumeSnapshot(state);
        stopResumePickerWatch(state);
    });
    safeSurface('stop claim', () => state.claimController?.abort());
    safeSurface('mcp diagnostics', () => state.mcpDiagnostics?.close());
    state.mcpDiagnostics = undefined;
    safeSurface('thinking setting', () => state.thinkingSetting?.dispose());
    try {
        await stopInlineShells(state);
    }
    catch (error) {
        fail(`inline shell cleanup failed: ${error instanceof Error ? error.message : String(error)}`);
    }
    // Quiesce the producers that can create live sessions after teardown starts:
    // finish the one bootstrap and an already-running fork/switch transition.
    // New transitions are rejected by state.disposed guards in their entry points.
    try {
        await state.bootstrapRun;
    }
    catch (error) {
        fail(`bootstrap barrier failed: ${error instanceof Error ? error.message : String(error)}`);
    }
    try {
        const coordinator = state.transitionCoordinator;
        if (typeof coordinator?.whenIdle === 'function')
            await coordinator.whenIdle();
    }
    catch (error) {
        fail(`transition idle wait failed: ${error instanceof Error ? error.message : String(error)}`);
    }
    // Sessions detached from the store/table by this teardown itself still need
    // their final flush; keep the exact objects until the coverage pass.
    const detachedSessions = new Map();
    // 1) 活会话表是唯一 enumerator：逐条目全量拆（带 clear，既有 teardown 语义）。
    // 先保存 Session 对象再摘表，保证后面的 cancel/flush/readback 仍有确定目标。
    // 当前窗口的选择器只用来排序（先停它，再停后台条目），不再是资源来源。
    const table = liveTableOf(state);
    const windowEntry = currentLiveEntryOf(state);
    const entries = [...table.values()];
    const orderedEntries = windowEntry === null
        ? entries
        : [windowEntry, ...entries.filter((entry) => entry !== windowEntry)];
    const handle = windowEntry?.handle ?? null;
    const handles = new Set(orderedEntries.map(entry => entry.handle));
    for (const entry of orderedEntries) {
        detachedSessions.set(entry.sessionId, entry.session);
        safeSurface(`surface dispose (${entry.sessionId})`, () => {
            const failures = disposeEntrySurfaces(entry, { clear: true });
            for (const failure of failures) {
                logger.error(`[dsh-build-tui] surface cleanup (${entry.sessionId}): ${failure}`);
            }
            if (failures.length > 0) {
                // Preserve the established teardown failure text (without the new
                // face-label prefix); the named details are logged above.
                const details = failures.map((failure) => {
                    const separator = failure.indexOf(': ');
                    return separator >= 0 ? failure.slice(separator + 2) : failure;
                });
                fail(`background surface dispose (${entry.sessionId}) failed: ${details.join('; ')}`);
            }
        });
        safeSurface(`detach (${entry.sessionId})`, () => dropLiveEntry(state, entry));
        safeSurface(`clear watermark (${entry.sessionId})`, () => clearSessionWatermark(state, entry.sessionId));
        if (entry === windowEntry)
            continue;
        try {
            await stopAgentForExit(entry.handle.agent, cause);
        }
        catch (error) {
            fail(`live-session cancel/wait failed (${entry.sessionId}): ${error instanceof Error ? error.message : String(error)}`);
        }
    }
    // 2) Close the user terminals and cancel / wait the live agent.
    try {
        await state.sideChats?.stopForExit(cause, handles);
    }
    catch (error) {
        fail(`side conversation cleanup failed: ${String(error)}`);
    }
    try {
        if (state.userTerminal !== undefined)
            await state.userTerminal.dispose();
    }
    catch (error) {
        fail(`user terminal cleanup failed: ${error instanceof Error ? error.message : String(error)}`);
    }
    if (handle !== null) {
        try {
            await stopAgentForExit(handle.agent, cause);
        }
        catch (error) {
            fail(`agent cancel/wait failed: ${error instanceof Error ? error.message : String(error)}`);
        }
    }
    // 2.5) Drain the submit lane before flushing the sessions.
    try {
        await state.submitLane.whenIdle();
    }
    catch (error) {
        fail(`submitLane.whenIdle failed: ${error instanceof Error ? error.message : String(error)}`);
    }
    // 3) flush EVERY session this process still owns (turn/end does not
    // guarantee persistence). A throw or `false` means durability is unproven:
    // the quit funnel must not report success in that case. Keep flushing the
    // remaining sessions so one failure does not hide the rest.
    {
        // Single enumeration after the transition barrier. A session that appears
        // later is unproven and fails closed -- never retried in a loop.
        const coverage = teardownSessions(state);
        const byId = new Map(coverage.sessions.map((session) => [String(session.id), session]));
        for (const [sessionId, session] of detachedSessions)
            byId.set(sessionId, session);
        if (!coverage.proven)
            fail(`live-session coverage unproven: ${coverage.reason}`);
        const flushed = new Set();
        for (const session of byId.values()) {
            const sessionId = String(session.id);
            flushed.add(sessionId);
            const store = state.sessions;
            if (store === null || typeof store.flush !== 'function') {
                fail(`flush unavailable for session ${sessionId}`);
                continue;
            }
            try {
                const participated = await store.flush(session);
                if (!participated)
                    fail(`no durability listener participated for session ${sessionId}`);
            }
            catch (error) {
                fail(`flush failed for session ${sessionId}: ${error instanceof Error ? error.message : String(error)}`);
            }
        }
        // `SessionStore.flush()` true only proves a listener participated, and a
        // `stat()` can see an old/unmaterialized snapshot. The public persistence
        // read handle proves the stored tail: flush active writers, then open each
        // live session read-only and require the event at its last live seq.
        const persistence = state.sessionPersistence ?? state.persistenceLookup?.() ?? null;
        if (persistence === null) {
            if (byId.size > 0)
                fail('session persistence unavailable; live-session durability unproven');
        }
        else {
            try {
                await persistence.flush();
            }
            catch (error) {
                fail(`persistence.flush failed: ${error instanceof Error ? error.message : String(error)}`);
            }
            for (const session of byId.values()) {
                const sessionId = String(session.id);
                const snapshotEvents = typeof session.snapshotEvents === 'function' ? session.snapshotEvents() : [];
                const snapshotSeq = snapshotEvents.length > 0
                    ? (typeof snapshotEvents[snapshotEvents.length - 1]?.seq === 'number'
                        ? snapshotEvents[snapshotEvents.length - 1].seq + 1
                        : snapshotEvents.length)
                    : 0;
                const liveSeq = Math.max(typeof session.seq === 'number' ? session.seq : 0, snapshotSeq);
                const expectedLast = liveSeq > 0 ? liveSeq - 1 : -1;
                let handle = null;
                try {
                    handle = await persistence.open(sessionId, 'read');
                    const storedHeader = handle.header;
                    const liveHeader = session.header;
                    if (storedHeader !== undefined && liveHeader !== undefined) {
                        const headerValue = (value) => value === undefined || value === null ? null : value;
                        for (const field of ['version', 'id', 'cwd', 'createdAt', 'isSeeded',
                            'parentSession']) {
                            if (JSON.stringify(headerValue(storedHeader[field])) !== JSON.stringify(headerValue(liveHeader[field]))) {
                                fail(`stored header ${field} differs from live session ${sessionId}`);
                                break;
                            }
                        }
                    }
                    if (expectedLast >= 0) {
                        const stored = await handle.read(expectedLast, 1);
                        const storedSeq = stored.events[0]?.seq;
                        if (typeof storedSeq !== 'number' || storedSeq !== expectedLast) {
                            fail(`stored log tail ${String(storedSeq)} behind live session ${sessionId} (expected seq ${expectedLast})`);
                        }
                    }
                    else {
                        // An empty live session is invisible in the event tail; require a
                        // public materialization marker. A pending create() has neither
                        // formatStatus nor sizeBytes, so existence/read-empty is not proof.
                        const snapshot = persistence.stat === undefined
                            ? undefined
                            : await persistence.stat(sessionId);
                        const materialized = snapshot !== undefined
                            && (snapshot.formatStatus === 'current' || typeof snapshot.sizeBytes === 'number');
                        if (!materialized)
                            fail(`empty live session ${sessionId} has no materialization marker`);
                    }
                }
                catch (error) {
                    fail(`persistence read-back failed for session ${sessionId}: ${error instanceof Error ? error.message : String(error)}`);
                }
                finally {
                    if (handle !== null) {
                        try {
                            await handle.close();
                        }
                        catch (error) {
                            fail(`persistence read-handle close failed for session ${sessionId}: ${error instanceof Error ? error.message : String(error)}`);
                        }
                    }
                }
            }
        }
        // No producer may add a live session after the barrier; if one appears,
        // report it instead of flushing in a retry loop.
        const after = teardownSessions(state);
        for (const session of after.sessions) {
            const sessionId = String(session.id);
            if (!flushed.has(sessionId) && !detachedSessions.has(sessionId)) {
                fail(`live session appeared during flush and was not covered: ${sessionId}`);
            }
        }
    }
    for (const owned of handles) {
        try {
            await owned.dispose();
        }
        catch (error) {
            fail(`agent release failed (${owned.agent.id}): ${String(error)}`);
        }
    }
    return { ok: failures.length === 0, failures };
}
//# sourceMappingURL=teardown.js.map