/**
 * source/purpose classification tests.
 *
 * The classifier must consume PUBLIC structured facts (`message.source.kind` /
 * `ContextForm` and dedicated event types) only — never message text or event
 * name prefixes — and must produce the same hint on replay and live paths.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { PresentationProjector } from '../src/projection.js';
import { classifyDisplayHint } from '../src/display-classification.js';
import { t } from '../src/i18n.js';
import type { JsonValue, PresentationEvent } from '../src/types.js';

function event(type: string, seq: number, data: JsonValue): never {
  return { type, seq, time: seq, data } as never;
}

function project(type: string, data: JsonValue, seq = 1): PresentationEvent {
  return new PresentationProjector().project(event(type, seq, data));
}

function hintOf(type: string, data: JsonValue): PresentationEvent['display'] {
  const raw = event(type, 1, data);
  const projected = new PresentationProjector().project(raw);
  return classifyDisplayHint(raw, projected);
}

function message(source: JsonValue, text = 'BODY-TEXT'): JsonValue {
  return { id: 'm1', role: 'user', content: [{ type: 'text', text }], source };
}

test('S2: system/developer role messages are context, never human', () => {
  const system = project('system/message', {
    message: {
      id: 's1',
      role: 'system',
      content: [{ type: 'text', text: 'SYS-TEXT' }],
      source: { kind: 'system-prompt' },
    },
  });
  assert.equal(system.display?.item, 'contextInjection');
  assert.equal(system.display?.label, t('display.context.system'));
  assert.equal(system.display?.body, 'SYS-TEXT');
  assert.ok(system.display?.raw !== undefined, 'raw original retained');

  const developer = project('developer/message', {
    message: {
      id: 'd1',
      role: 'developer',
      content: [{ type: 'text', text: 'DEV-TEXT' }],
      source: { kind: 'tool-registry' },
    },
  });
  assert.equal(developer.display?.item, 'contextInjection');
  assert.match(developer.display?.label ?? '', /tool-registry/);
  assert.equal(developer.display?.body, 'DEV-TEXT');
});

test('S2: human user message keeps the existing locked User node (no hint)', () => {
  assert.equal(hintOf('user/message', message({ kind: 'user' }, 'hello')), undefined);
});

test('S2: ambient context producers map to contextInjection with structured labels', () => {
  const shapes: Array<[string, JsonValue, (label: string) => void]> = [
    [
      'agent-instructions',
      message({ kind: 'agent-instructions', form: 'instructions', changes: [{ path: '/w/AGENTS.md' }] }),
      (label) => assert.match(label, /AGENTS\.md/),
    ],
    [
      'skill-catalog',
      message({
        kind: 'skill-catalog',
        form: 'catalog',
        entries: [
          { name: 'alpha', description: 'A' },
          { name: 'beta', description: 'B' },
        ],
      }),
      (label) => assert.equal(label, t('display.context.skill_catalog', { n: 2 })),
    ],
    [
      'skill-invocation',
      message({ kind: 'skill-invocation', form: 'instructions', name: 'alpha' }),
      (label) => assert.equal(label, t('display.context.skill_invocation', { name: 'alpha' })),
    ],
    [
      'runtime-context',
      message({ kind: 'runtime-context', form: 'snapshot', sections: [{ name: 'env', text: 'X=1' }] }),
      (label) => assert.equal(label, t('display.context.runtime')),
    ],
    [
      'working-directory',
      message({ kind: 'working-directory' }),
      (label) => assert.equal(label, t('display.context.working_directory')),
    ],
  ];
  for (const [name, data, check] of shapes) {
    const projected = project('user/message', data);
    const hint = classifyDisplayHint(event('user/message', 1, data), projected);
    assert.equal(hint?.item, 'contextInjection', `${name} item`);
    check(hint?.label ?? '');
    assert.equal(typeof hint?.body, 'string', `${name} body`);
  }
});

test('S2: pinned goal/compact/plan-mode producer shapes use purpose labels', () => {
  // Shapes copied from the installed 0.2.1-rc.5 producers (unchanged since rc.2):
  // dsh-goal-round-driver/lib/index.js:144-151, dsh-compaction/lib/index.js:116-121,
  // dsh-plan-mode/lib/index.js:404-414.
  const goal = hintOf(
    'user/message',
    message({ kind: 'goal', goalId: 'goal-1', revision: 2, round: 3 }, 'GOAL-BODY'),
  );
  assert.equal(goal?.item, 'contextInjection');
  assert.equal(goal?.label, t('display.context.goal', { round: 3 }));
  assert.equal(goal?.body, 'GOAL-BODY');

  const checkpoint = hintOf(
    'user/message',
    message({ kind: 'compact-checkpoint', compactionId: 'compact-1' }, 'SUMMARY-BODY'),
  );
  assert.equal(checkpoint?.item, 'contextInjection');
  assert.equal(checkpoint?.label, t('display.context.compact_checkpoint'));

  const plan = hintOf(
    'user/message',
    message(
      { kind: 'plan-mode', form: 'notice', summary: 'The user switched this session to plan mode.' },
      'PLAN-BODY',
    ),
  );
  assert.equal(plan?.item, 'contextInjection', 'Default context gate stays');
  assert.equal(
    plan?.label,
    t('display.context.plan_mode', { summary: 'The user switched this session to plan mode.' }),
  );
  assert.doesNotMatch(plan?.label ?? '', /System instructions|系统指令/);
  assert.equal(plan?.body, 'PLAN-BODY');
  assert.ok(plan?.raw !== undefined, 'complete raw retained');
});

test('S2: model-selection notice is route, not context or human content', () => {
  const data = message({
    kind: 'model-selection',
    form: 'notice',
    summary: 'a/flash → b/pro',
  });
  const hint = hintOf('user/message', data);
  assert.equal(hint?.item, 'requestRoute');
  assert.match(hint?.label ?? '', /a\/flash/);
});

test('S2: relay/recall content is visible as labelled content, not a human bubble', () => {
  const relay = hintOf(
    'user/message',
    message({ kind: 'agent-message', form: 'relay', senderSessionId: 'session-1234567890' }),
  );
  assert.equal(relay?.item, 'user');
  assert.match(relay?.label ?? '', /session-/);
  const recall = hintOf(
    'user/message',
    message({ kind: 'session-reference', form: 'recall', references: [{ label: 'x' }] }),
  );
  assert.equal(recall?.item, 'user');
  assert.match(recall?.label ?? '', /1/);
});

test('S2: a notice is an account of an event, not ambient context or human speech', () => {
  // The pinned 0.2.1-rc.5 notice producers carry kind + form:'notice' +
  // summary + real content. Unknown notice producers remain reachable too.
  const subagent = hintOf(
    'user/message',
    message(
      { kind: 'subagent-settled', form: 'notice', summary: 'child finished', senderSessionId: 'child-abcdef123456' },
      'CHILD CLOSING OUTPUT\nStructured result: {"ok":true}',
    ),
  );
  assert.equal(subagent?.item, 'user', 'subagent notice is reachable, never hidden as a duplicate diagnostic');
  assert.match(subagent?.label ?? '', /child-ab/);
  assert.match(subagent?.label ?? '', /child finished/);
  assert.match(subagent?.body ?? '', /CHILD CLOSING OUTPUT/);

  const webhook = hintOf(
    'user/message',
    message({ kind: 'webhook', form: 'notice', summary: 'deploy finished', provider: 'ci', deliveryId: 'd1' }),
  );
  assert.equal(webhook?.item, 'user');
  assert.match(webhook?.label ?? '', /deploy finished/);

  const unknownNotice = hintOf(
    'user/message',
    message({ kind: 'mystery-producer', form: 'notice', summary: 'something happened' }),
  );
  assert.equal(unknownNotice?.item, 'user', 'valid unknown notice stays reachable');
  assert.match(unknownNotice?.label ?? '', /something happened/);
});

test('S2: verified pure completion notices are Debug; context/checkpoint stay ambient', () => {
  const toolJobs = hintOf('user/message', message({ kind: 'tool-jobs', form: 'notice', summary: 'bash sleep done' }));
  assert.equal(toolJobs?.item, 'sessionLifecycle', 'S1 job nodes own status/details');

  const checkpoint = hintOf(
    'user/message',
    message({ kind: 'compact-checkpoint', compactionId: 'c1' }, 'summary text'),
  );
  assert.equal(checkpoint?.item, 'contextInjection');

  const approval = hintOf('user/message', message({ kind: 'user-approval' }, 'approval policy changed'));
  assert.equal(approval?.item, 'user', 'approval account stays visible');

  const reply = hintOf('user/message', message({ kind: 'user-question-reply', callId: 'c1', outcome: 'answered' }));
  assert.equal(reply?.item, 'user');
});

test('S2: unknown producer kind and missing source are unknownFallback, never human', () => {
  const unknownKind = hintOf('user/message', message({ kind: 'mystery-producer' }));
  assert.equal(unknownKind?.item, 'unknownFallback');
  assert.match(unknownKind?.label ?? '', /mystery-producer/);
  const missing = hintOf('user/message', {
    id: 'u1',
    role: 'user',
    content: [{ type: 'text', text: 'no-source' }],
  });
  assert.equal(missing?.item, 'unknownFallback');
  const malformed = hintOf('user/message', {
    id: 'u2',
    role: 'user',
    content: [{ type: 'text', text: 'bad-source' }],
    source: 'not-an-object',
  });
  assert.equal(malformed?.item, 'unknownFallback');
  assert.ok(malformed?.raw !== undefined, 'raw data retained, no invented identity');
});

test('S2: classification never reads message text for the class', () => {
  // Text says "AGENTS.md" / "system" but the structured source says plugin
  // content: the structured kind wins.
  const hint = hintOf(
    'user/message',
    message({ kind: 'agent-message', form: 'relay', senderSessionId: 'abc' }, 'AGENTS.md system prompt'),
  );
  assert.equal(hint?.item, 'user');
});

test('S2: dedicated title/request/inbox/meta events classify by purpose', () => {
  const title = project('session/title', { title: 'Real title' });
  assert.deepEqual(title.display, { node: false, title: 'Real title' });
  assert.equal(classifyDisplayHint(event('session/title', 2, { title: 'Real title' }), title)?.node, false);

  const request = project('request/context', {
    provider: 'sample-host',
    model: 'example-model-small',
    contextWindow: 128000,
  });
  assert.equal(request.display?.item, 'requestRoute');
  assert.match(request.display?.label ?? '', /128000/);

  const header = project('request/header', {
    reason: 'change',
    header: { config: { provider: 'p', model: 'm' } },
  });
  assert.equal(header.display?.item, 'requestRoute');
  const initial = project('request/header', {
    reason: 'initial',
    header: { config: { provider: 'p', model: 'm' } },
  });
  assert.equal(initial.display, undefined, 'initial header feeds Status only');

  const splice = project('agent/inbox/spliced', {
    target: 'next-turn',
    start: 0,
    inserted: [{}],
    removedCount: 2,
  });
  assert.equal(splice.display?.item, 'sessionLifecycle');
  assert.match(splice.display?.label ?? '', /next-turn/);

  const changes = project('workspace/changes', { turn: 3 });
  assert.equal(changes.display?.item, 'contextInjection');
  assert.match(changes.display?.label ?? '', /3/);
});

test('S2: unknown event type keeps its type and full raw data', () => {
  const projected = project('memory/recall', { text: 'remember this' });
  assert.equal(projected.kind, 'memory/recall');
  assert.equal(projected.display?.item, 'unknownFallback');
  assert.match(projected.display?.label ?? '', /memory\/recall/);
  assert.equal(projected.display?.body, 'remember this');
  assert.ok(projected.display?.raw !== undefined);
});

test('S2: replay fold and live project() carry the identical hint', () => {
  const events = [
    event('user/message', 1, message({ kind: 'agent-instructions', form: 'instructions', changes: [{ path: 'AGENTS.md' }] })),
    event('memory/recall', 2, { text: 'x' }),
    event('session/title', 3, { title: 'T' }),
  ];
  const replay = new PresentationProjector().fold(events as never);
  const live = events.map((item) => new PresentationProjector().project(item as never));
  assert.deepEqual(
    replay.map((item) => item.display),
    live.map((item) => item.display),
    'replay/live classification identical',
  );
});

test('S2: manual shell carrier and image offload keep dedicated semantics (no hint)', () => {
  const shell = project('user/message', {
    id: 'u1',
    role: 'user',
    content: [{ type: 'text', text: '!ls' }],
    source: { kind: 'dsh-build' },
    meta: {
      'dsh-build/shell': {
        version: 1,
        executionId: 'e1',
        submissionId: 's1',
        command: 'ls',
        cwd: '/tmp',
        state: 'success',
      },
    },
  });
  assert.equal(shell.kind, 'dsh-build/shell');
  assert.equal(shell.display, undefined);
});

test('host receipts and metadata retain debug facts without becoming unknown boundaries', () => {
  const lifecycle = [
    'session-log-deepseek/delivery-accepted', 'action-cards/decision',
    'feedback/message-delete', 'feedback/message-put', 'feedback/record',
    'schedule/change', 'working-directory/change', 'subagent/catalog',
    'subagent/descriptor', 'team/message/delivered',
  ];
  const routes = [
    'agent-preset/selected', 'model/selection', 'subagent/model-selection-policy',
    'web/deepseek-search-llm-request',
  ];
  const events = [...lifecycle, ...routes, 'session-log-deepseek/future'].map(
    (type, seq) => event(type, seq, { sessionId: 's', throughSeq: seq }),
  );
  const projector = new PresentationProjector();
  const live = events.map(e => projector.project(e));
  assert.deepEqual(new PresentationProjector().fold(events), live);
  for (const { kind, display, payload } of live) {
    const item = lifecycle.includes(kind) ? 'sessionLifecycle'
      : routes.includes(kind) ? 'requestRoute' : 'unknownFallback';
    assert.equal(display?.item, item, kind);
    assert.deepEqual(display.raw, payload);
  }
});
