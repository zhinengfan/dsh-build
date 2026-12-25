var __addDisposableResource = (this && this.__addDisposableResource) || function (env, value, async) {
    if (value !== null && value !== void 0) {
        if (typeof value !== "object" && typeof value !== "function") throw new TypeError("Object expected.");
        var dispose, inner;
        if (async) {
            if (!Symbol.asyncDispose) throw new TypeError("Symbol.asyncDispose is not defined.");
            dispose = value[Symbol.asyncDispose];
        }
        if (dispose === void 0) {
            if (!Symbol.dispose) throw new TypeError("Symbol.dispose is not defined.");
            dispose = value[Symbol.dispose];
            if (async) inner = dispose;
        }
        if (typeof dispose !== "function") throw new TypeError("Object not disposable.");
        if (inner) dispose = function() { try { inner.call(this); } catch (e) { return Promise.reject(e); } };
        env.stack.push({ value: value, dispose: dispose, async: async });
    }
    else if (async) {
        env.stack.push({ async: true });
    }
    return value;
};
var __disposeResources = (this && this.__disposeResources) || (function (SuppressedError) {
    return function (env) {
        function fail(e) {
            env.error = env.hasError ? new SuppressedError(e, env.error, "An error was suppressed during disposal.") : e;
            env.hasError = true;
        }
        var r, s = 0;
        function next() {
            while (r = env.stack.pop()) {
                try {
                    if (!r.async && s === 1) return s = 0, env.stack.push(r), Promise.resolve().then(next);
                    if (r.dispose) {
                        var result = r.dispose.call(r.value);
                        if (r.async) return s |= 2, Promise.resolve(result).then(next, function(e) { fail(e); return next(); });
                    }
                    else s |= 1;
                }
                catch (e) {
                    fail(e);
                }
            }
            if (s === 1) return env.hasError ? Promise.reject(env.error) : Promise.resolve();
            if (env.hasError) throw env.error;
        }
        return next();
    };
})(typeof SuppressedError === "function" ? SuppressedError : function (error, suppressed, message) {
    var e = new Error(message);
    return e.name = "SuppressedError", e.error = error, e.suppressed = suppressed, e;
});
import { SessionId } from '@deepseek-ai/dsh-session';
import { currentProjection } from './projection-read.js';
/** The view query is valid even when Team mode is disabled. */
export function readTeamProjection(agent) {
    const projections = agent.ctx.get('sessionProjections');
    try {
        return currentProjection(projections?.getProjections(agent.session, ['agentTeam']), 'agentTeam');
    }
    catch {
        return undefined;
    }
}
export function explicitResume(args, profile) {
    if (args.length === 0)
        return undefined;
    const resumeArgs = args[0] === '--backend=dsh' ? args.slice(1) : args;
    const [flag, value] = resumeArgs;
    const sessionId = flag === '--resume' && resumeArgs.length === 2
        ? value
        : resumeArgs.length === 1 && flag?.startsWith('--resume=')
            ? flag.slice('--resume='.length)
            : undefined;
    if (sessionId === undefined || sessionId.trim() !== sessionId || !sessionId || sessionId.startsWith('-')) {
        throw new Error(`Usage: dsh --profile ${profile || '<profile>'} --resume <session-id>`);
    }
    return sessionId;
}
/** Verify the durable address before asking the ordinary Agent registry to resume it. */
export async function verifyExplicitResume(ctx, target) {
    const env_1 = { stack: [], error: void 0, hasError: false };
    try {
        const query = ctx.get('sessionQuery');
        if (query === undefined)
            throw new Error('Session Query unavailable');
        const observation = __addDisposableResource(env_1, await query.observeSession(SessionId(target), { projectionMode: 'none' }), false);
        if (observation.header.id !== target)
            throw new Error('Session Query returned a different session');
        if (observation.header.origin === 'subagent') {
            throw new Error('Open the root session and select this member from /team');
        }
    }
    catch (e_1) {
        env_1.error = e_1;
        env_1.hasError = true;
    }
    finally {
        __disposeResources(env_1);
    }
}
export async function renameSession(ctx, session, title) {
    const service = ctx.get('sessionTitle');
    const sessions = ctx.get('sessions');
    if (service === undefined || sessions === undefined)
        throw new Error('Session title service unavailable');
    const renamed = service.rename(session, title);
    try {
        await sessions.flush(session);
    }
    catch (error) {
        throw new Error(`Title changed to “${renamed.title}”, but saving failed: ${error instanceof Error ? error.message : String(error)}`);
    }
    return renamed.title;
}
//# sourceMappingURL=team-session.js.map