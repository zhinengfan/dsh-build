/**
 * dsh-build — source/purpose classification (TS-owned meaning).
 *
 * One pure function classifies a durable `SessionEvent` into a presentation
 * {@link DisplayHint} from PUBLIC structured facts only:
 *
 * - the dedicated event type (title / request / inbox / meta events), and
 * - for messages, the producer-owned `message.source.kind` + `ContextForm`.
 *
 * It never inspects message text to decide a class, never guesses from event
 * name prefixes, and never mutates the Session Log or the projection payload.
 * `projection.ts` calls it exactly once per projected event, so replay, live
 * and resync share the same classification. Rust consumes the hint verbatim:
 * it does not model host vocabulary or tool semantics.
 */
import type { SessionEvent } from '@deepseek-ai/dsh-session';
import { t } from './i18n.js';
import type { DisplayHint, JsonValue, PresentationEvent } from './types.js';

type Obj = Record<string, unknown>;

function obj(value: unknown): Obj | undefined {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    ? (value as Obj)
    : undefined;
}

function str(value: unknown): string | undefined {
  return typeof value === 'string' && value.length > 0 ? value : undefined;
}

function count(value: unknown): number {
  return Array.isArray(value) ? value.length : 0;
}

/** Readable body from the projected payload (already flattened by projection). */
function projectedBody(projected: PresentationEvent): string | undefined {
  const payload = projected.payload;
  if (typeof payload === 'string') return payload.length > 0 ? payload : undefined;
  const record = obj(payload);
  if (record === undefined) return undefined;
  return str(record.content) ?? str(record.text);
}

function rawOf(event: unknown): JsonValue {
  return (event as { data?: unknown }).data as JsonValue;
}

/** Structural event view: the DSH SessionEvent union is merge-extensible. */
function eventType(event: SessionEvent): string {
  return (event as unknown as { type: string }).type;
}

function eventData(event: SessionEvent): unknown {
  return (event as unknown as { data?: unknown }).data;
}

function pretty(value: unknown): string {
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return '[unserializable]';
  }
}

/** Human-readable fallback body for an unknown extension. */
function unknownBody(projected: PresentationEvent): string {
  return (
    projectedBody(projected) ??
    (() => {
      const record = obj(projected.payload);
      if (record === undefined) return pretty(projected.payload);
      const readable = str(record.text) ?? str(record.message) ?? str(record.summary);
      return readable ?? pretty(projected.payload);
    })()
  );
}

function info(
  item: NonNullable<DisplayHint['item']>,
  label: string,
  body: string | undefined,
  raw: JsonValue | undefined,
): DisplayHint {
  return {
    item,
    label,
    ...(body !== undefined && body.length > 0 ? { body } : {}),
    ...(raw !== undefined ? { raw } : {}),
  };
}

/** Known producer kinds that are ordinary ambient context, not content:
 * instructions/catalog/snapshot-like material the user did not type. */
const CONTEXT_KINDS = new Set([
  'agent-instructions',
  'skill-catalog',
  'skill-invocation',
  'runtime-context',
  'time-context',
  'tmux-context',
  'working-directory',
  'tool-registry',
  'ptc-mode',
  'tool-cordis',
  'cordis-host-runner',
  'system-prompt',
  'plan-mode',
  'schedule',
  // `/goal` continuation rounds and compaction checkpoints are runtime-written
  // context, not human turns; Verbose keeps the summary reachable.
  'goal',
  'compact-checkpoint',
  'compact-basic',
]);

/** Message kinds addressed TO this session: visible labelled content. */
const CONTENT_KINDS = new Set(['session-reference', 'agent-message', 'team-message']);

/** The only `notice` producer proven to be a pure completion account of an
 * action already renders (pinned 0.2.1-rc.5: kind/form/summary/content;
 * every unlinked `job/registered`/`job_settled` still gets its own task node
 * with status/details). Not a general rule for other notices. */
const PURE_COMPLETION_NOTICES = new Set(['tool-jobs']);

const CONTEXT_FORMS = new Set(['instructions', 'catalog', 'snapshot']);
const CONTENT_FORMS = new Set(['relay', 'recall']);

function instructionLabel(source: Obj): string {
  const paths = Array.isArray(source.changes)
    ? source.changes
        .map((change) => str(obj(change)?.path))
        .filter((path): path is string => path !== undefined)
        .map((path) => path.split(/[\\/]/).filter(Boolean).pop() ?? path)
    : [];
  const unique = [...new Set(paths)];
  if (unique.length === 0) return t('display.context.instructions_plain');
  const names = unique.slice(0, 2).join('、');
  return t('display.context.instructions', { names });
}

function catalogBody(source: Obj): string | undefined {
  const entries = Array.isArray(source.entries) ? source.entries : [];
  const lines = entries
    .map((entry) => {
      const item = obj(entry);
      const name = str(item?.name);
      if (name === undefined) return undefined;
      const description = str(item?.description);
      return description === undefined ? name : `${name} — ${description}`;
    })
    .filter((line): line is string => line !== undefined);
  return lines.length > 0 ? lines.join('\n') : undefined;
}

function snapshotBody(source: Obj): string | undefined {
  const sections = Array.isArray(source.sections) ? source.sections : [];
  const lines = sections
    .map((section) => {
      const item = obj(section);
      const name = str(item?.name);
      const text = str(item?.text);
      if (text === undefined) return undefined;
      return name === undefined ? text : `[${name}]\n${text}`;
    })
    .filter((line): line is string => line !== undefined);
  return lines.length > 0 ? lines.join('\n\n') : undefined;
}

/** One-line account for a producer-declared `notice` form (pinned shape:
 * `summary` is required and bounded; the message body carries the detail). */
function noticeLabel(kind: string | undefined, source: Obj, projected: PresentationEvent): string {
  const summary = str(source.summary) ?? projectedBody(projected);
  switch (kind) {
    case 'subagent-settled': {
      const sender = str(source.senderSessionId);
      const id = sender === undefined ? '?' : sender.slice(0, 8);
      const outcome = [str(source.stopReason), summary].filter(Boolean).join(' · ');
      return outcome
        ? t('display.notice.subagent_summary', { id, summary: outcome })
        : t('display.notice.subagent', { id });
    }
    case 'user-approval':
      return t('display.notice.approval');
    case 'user-question-reply':
      return t('display.notice.question_reply');
    case 'team-message': {
      const sender = str(source.senderName);
      return sender === undefined
        ? t('display.notice.team_message_plain')
        : t('display.notice.team_message', { name: sender });
    }
    case 'webhook':
      // Webhook source carries provider/rule identity; the notice summary is
      // still the producer's one-line account.
      return summary === undefined ? t('display.notice.plain') : t('display.notice.summary', { summary });
    default:
      return summary === undefined ? t('display.notice.plain') : t('display.notice.summary', { summary });
  }
}

/** Classify one `user/message` by its producer-owned source. */
function classifyUserMessage(event: SessionEvent, projected: PresentationEvent): DisplayHint | undefined {
  const data = obj(eventData(event));
  const source = obj(data?.source);
  if (source === undefined) {
    // Admission requires a producer-owned source. A missing/non-object
    // source is malformed or foreign: never a human bubble, never a guessed
    // "unknown user content" card. Retained as an unknown extension.
    return info(
      'unknownFallback',
      t('display.unknown.kind', { kind: 'user/message' }),
      undefined,
      eventData(event) as JsonValue,
    );
  }
  const kind = str(source.kind);
  if (kind === 'user') return undefined; // human input: existing locked User node
  if (kind === 'model-selection') {
    const summary = str(source.summary) ?? projectedBody(projected);
    return info(
      'requestRoute',
      summary === undefined
        ? t('display.route.model_selection_plain')
        : t('display.route.model_selection', { summary }),
      projectedBody(projected),
      rawOf(event),
    );
  }
  if (kind !== undefined && CONTEXT_KINDS.has(kind)) {
    if (kind === 'agent-instructions') {
      return info('contextInjection', instructionLabel(source), projectedBody(projected), rawOf(event));
    }
    if (kind === 'skill-catalog') {
      const n = count(source.entries);
      return info(
        'contextInjection',
        t('display.context.skill_catalog', { n }),
        catalogBody(source) ?? projectedBody(projected),
        rawOf(event),
      );
    }
    if (kind === 'skill-invocation') {
      const name = str(source.name) ?? kind;
      return info(
        'contextInjection',
        t('display.context.skill_invocation', { name }),
        projectedBody(projected),
        rawOf(event),
      );
    }
    if (kind === 'runtime-context') {
      return info(
        'contextInjection',
        t('display.context.runtime'),
        snapshotBody(source) ?? projectedBody(projected),
        rawOf(event),
      );
    }
    if (kind === 'time-context' || kind === 'tmux-context') {
      return info(
        'contextInjection',
        kind === 'time-context' ? t('display.context.time') : t('display.context.tmux'),
        snapshotBody(source) ?? projectedBody(projected),
        rawOf(event),
      );
    }
    if (kind === 'working-directory') {
      return info('contextInjection', t('display.context.working_directory'), projectedBody(projected), rawOf(event));
    }
    if (kind === 'goal') {
      const round = typeof source.round === 'number' ? source.round : undefined;
      return info(
        'contextInjection',
        round === undefined
          ? t('display.context.goal_plain')
          : t('display.context.goal', { round }),
        projectedBody(projected),
        rawOf(event),
      );
    }
    if (kind === 'compact-checkpoint' || kind === 'compact-basic') {
      return info('contextInjection', t('display.context.compact_checkpoint'), projectedBody(projected), rawOf(event));
    }
    if (kind === 'plan-mode') {
      // The pinned producer narrates a user switch; it is context/state, not
      // system instructions and not a generic human notice. The Default
      // context gate stays; the label names the actual purpose.
      const summary = str(source.summary);
      return info(
        'contextInjection',
        summary === undefined
          ? t('display.context.plan_mode_plain')
          : t('display.context.plan_mode', { summary }),
        projectedBody(projected),
        rawOf(event),
      );
    }
    // tool-registry / ptc-mode / schedule / other known tool/program context.
    return info('contextInjection', t('display.context.developer', { kind }), projectedBody(projected), rawOf(event));
  }
  if (kind !== undefined && PURE_COMPLETION_NOTICES.has(kind)) {
    // Verified pinned producer + coverage: the durable job task node owns
    // status/details, so this one-off completion account is Debug-only.
    return info('sessionLifecycle', t('display.lifecycle.tool_jobs'), projectedBody(projected), rawOf(event));
  }
  const form = str(source.form);
  if (kind === 'subagent-settled' || kind === 'user-approval' || form === 'notice') {
    // A notice is a one-off account of something that already happened, not
    // ambient context and not human speech. Keep the producer's summary row
    // and the full body reachable under the locked content gate; the label
    // names the source so it never impersonates a human message.
    return info('user', noticeLabel(kind, source, projected), projectedBody(projected), rawOf(event));
  }
  if (kind === 'user-question-reply') {
    // The blocking question surface owns the interaction; the durable answer
    // message is still visible content (the user's actual answers), labelled
    // by origin rather than rendered as a typed human bubble.
    return info(
      'user',
      t('display.notice.question_reply'),
      projectedBody(projected),
      rawOf(event),
    );
  }
  if (kind !== undefined && CONTENT_KINDS.has(kind)) {
    if (kind === 'session-reference') {
      const n = count(source.references);
      return info('user', t('display.content.session_reference', { n }), projectedBody(projected), rawOf(event));
    }
    if (kind === 'team-message') {
      const sender = str(source.senderName);
      return info(
        'user',
        sender === undefined
          ? t('display.notice.team_message_plain')
          : t('display.notice.team_message', { name: sender }),
        projectedBody(projected),
        rawOf(event),
      );
    }
    const sender = str(source.senderSessionId);
    return info(
      'user',
      sender === undefined
        ? t('display.content.agent_message', { id: '?' })
        : t('display.content.agent_message', { id: sender.slice(0, 8) }),
      projectedBody(projected),
      rawOf(event),
    );
  }
  if (form !== undefined && CONTEXT_FORMS.has(form)) {
    return info(
      'contextInjection',
      t('display.context.form', { kind: kind ?? form }),
      projectedBody(projected),
      rawOf(event),
    );
  }
  if (form !== undefined && CONTENT_FORMS.has(form)) {
    return info('user', t('display.content.agent_message', { id: kind ?? form }), projectedBody(projected), rawOf(event));
  }
  // Unknown producer kind / unknown form: undeclared purpose. Hidden by
  // default, retained in full for Debug.
  return info(
    'unknownFallback',
    t('display.unknown.kind', { kind: kind ?? form ?? 'user/message' }),
    projectedBody(projected),
    rawOf(event),
  );
}

function classifyRoleMessage(
  event: SessionEvent,
  projected: PresentationEvent,
  role: 'system' | 'developer',
): DisplayHint {
  const data = obj(eventData(event));
  const message = obj(data?.message);
  const source = obj(message?.source);
  const kind = str(source?.kind);
  const raw = obj(projected.payload)?.original as JsonValue | undefined;
  if (role === 'system') {
    return info('contextInjection', t('display.context.system'), projectedBody(projected), raw ?? rawOf(event));
  }
  return info(
    'contextInjection',
    kind === undefined ? t('display.context.system') : t('display.context.developer', { kind }),
    projectedBody(projected),
    raw ?? rawOf(event),
  );
}

/**
 * The one classifier: `undefined` = keep the existing node semantics (human,
 * assistant, tool, turn/step, compaction, approval, retry, todo, job facts).
 */
export function classifyDisplayHint(
  event: SessionEvent,
  projected: PresentationEvent,
): DisplayHint | undefined {
  const type = eventType(event);
  const data = obj(eventData(event));
  switch (type) {
    case 'system/message':
      return classifyRoleMessage(event, projected, 'system');
    case 'developer/message':
      return classifyRoleMessage(event, projected, 'developer');
    case 'user/message':
      return classifyUserMessage(event, projected);
    case 'session-log-deepseek/delivery-accepted':
    case 'action-cards/decision':
    case 'feedback/message-delete':
    case 'feedback/message-put':
    case 'feedback/record':
    case 'schedule/change':
    case 'working-directory/change':
    case 'subagent/catalog':
    case 'subagent/descriptor':
    case 'team/message/delivered':
      return info('sessionLifecycle', type, undefined, rawOf(event));
    case 'agent-preset/selected':
    case 'model/selection':
    case 'subagent/model-selection-policy':
    case 'web/deepseek-search-llm-request':
      return info('requestRoute', type, undefined, rawOf(event));
    case 'session/title': {
      const title = str(data?.title);
      return title === undefined ? { node: false } : { node: false, title };
    }
    case 'session/title-llm-request': {
      const provider = str(obj(data?.route)?.provider) ?? str(data?.titleProvider);
      const label =
        provider === undefined
          ? t('display.lifecycle.title_request_plain')
          : t('display.lifecycle.title_request', { provider });
      return info('sessionLifecycle', label, projectedBody(projected), rawOf(event));
    }
    case 'agent/inbox/spliced': {
      const target = str(data?.target) ?? 'inbox';
      const inserted = count(data?.inserted);
      const removed = typeof data?.removedCount === 'number' ? data.removedCount : 0;
      return info(
        'sessionLifecycle',
        t('display.lifecycle.inbox_splice', { target, inserted, removed }),
        undefined,
        rawOf(event),
      );
    }
    case 'request/header': {
      if (str(data?.reason) !== 'change') return undefined; // initial/resume feed Status only
      const config = obj(obj(data?.header)?.config);
      const provider = str(config?.provider);
      const model = str(config?.model);
      const route = [provider, model].filter(Boolean).join('/');
      const label =
        route.length === 0
          ? t('display.route.header_change_plain')
          : t('display.route.header_change', { route });
      return info('requestRoute', label, undefined, rawOf(event));
    }
    case 'request/context': {
      const provider = str(data?.provider);
      const model = str(data?.model);
      const route = [provider, model].filter(Boolean).join('/');
      const contextWindow = typeof data?.contextWindow === 'number' ? data.contextWindow : undefined;
      const label = t('display.route.context', {
        route: route.length === 0 ? '?' : route,
      });
      const withCtx = contextWindow === undefined ? label : `${label} · ctx ${contextWindow}`;
      return info('requestRoute', withCtx, undefined, rawOf(event));
    }
    case 'workspace/changes': {
      if (obj(projected.payload)?.changes) return undefined;
      const turn = data?.turn;
      const label =
        typeof turn === 'number'
          ? t('display.context.workspace_changes', { n: turn })
          : t('display.context.workspace_changes_plain');
      return info('contextInjection', label, undefined, rawOf(event));
    }
    case 'approval/policy':
      return info('sessionLifecycle', t('display.lifecycle.approval_policy'), undefined, rawOf(event));
    case 'command/run':
    case 'command/done': {
      const name = str(data?.name) ?? 'command';
      return info('sessionLifecycle', t('display.lifecycle.command', { name }), undefined, rawOf(event));
    }
    case 'permission/preset':
      return info('sessionLifecycle', t('display.lifecycle.permission'), undefined, rawOf(event));
    case 'sandbox/mode':
      return info('sessionLifecycle', t('display.lifecycle.sandbox'), undefined, rawOf(event));
    default:
      break;
  }
  // Unknown durable extension: the fold preserved the original type as the
  // presentation kind. Keep the data (raw) but hide it outside Debug.
  if (projected.kind === type) {
    return info(
      'unknownFallback',
      t('display.unknown.event', { kind: type }),
      unknownBody(projected),
      rawOf(event),
    );
  }
  return undefined;
}
