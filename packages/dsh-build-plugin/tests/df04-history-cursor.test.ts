/**
 * repair: dynamic host/receipt checks.
 *
 * Draft receipts distinguish ordinary message submission from command settlement.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { Context } from '@deepseek-ai/cordis';
import type { Logger } from '@deepseek-ai/cordis';
import { testSession } from './helpers/session.js';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { PluginConfig, PresentationEvent } from '../src/types.js';
import { submitOrdinaryUserMessage } from '../src/actions/composer.js';
import { handleAction } from '../src/index.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { RuntimeState } from '../src/runtime/state.js';
import { CommandBridge } from '../src/commands.js';
import type { CommandRuntimeLike } from '../src/commands.js';
import type { AgentPresetsLike, SkillRegistryLike } from '../src/skills.js';
import { setUiLocale } from '../src/i18n.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

setUiLocale('zh');

const logger = {
  info: () => {},
  warn: () => {},
  error: () => {},
  debug: () => {},
} as unknown as Logger;

const settle = async (): Promise<void> => {
  for (let i = 0; i < 20; i += 1) {
    await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve, 1));
  }
};

async function harness(options: {
  skillFound: boolean;
  lookupFails?: boolean;
  register?: string;
  commandError?: boolean;
}) {
  const ctx = new Context();
  const session = await testSession(ctx, `df04-hc-${Math.random().toString(36).slice(2)}`);
  const events: PresentationEvent[] = [];
  const messages: Array<{ content: unknown[] }> = [];
  const executed: string[] = [];
  const agent = {
    id: 'agent-1',
    ctx,
    session,
    status: 'idle',
    followup: (message: { content: unknown[] }) => messages.push(message),
    steer: (message: { content: unknown[] }) => messages.push(message),
  } as unknown as Agent;
  const registered = new Map<string, { name: string; description: string }>();
  if (options.register !== undefined) {
    registered.set(options.register, { name: options.register, description: 'registered' });
  }
  const commands: CommandRuntimeLike = {
    list: () => [...registered.values()],
    register: (definition) => {
      registered.set(definition.name, definition as never);
      return () => registered.delete(definition.name);
    },
    execute: async (_agent, line) => {
      executed.push(line);
      return { commandId: 'cmd-1', result: options.commandError
        ? { kind: 'error' as const, text: 'rejected' }
        : { kind: 'success' as const } };
    },
  };
  const skillRegistry: SkillRegistryLike = {
    list: async () => [],
    get: async (name) => {
      if (options.lookupFails === true) throw new Error('skill registry temporarily unreadable');
      return options.skillFound
        ? { name, description: 'native skill', invocation: { userInvocable: true } }
        : undefined;
    },
  };
  const presets: AgentPresetsLike = {
    serviceFor: () => skillRegistry,
    composedPreset: () => 'preset-a',
  };
  const state = {
    disposed: false,
    inputStopped: false,
    session,
    handle: { agent },
    tuiReady: true,
    native: { pushEvents: (batch: PresentationEvent[]) => events.push(...batch) },
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    transitionCoordinator: new AgentTransitionCoordinator(),
    modelSelectionRef: { current: { provider: 'p', model: 'm' } },
    callbacks: {},
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  const unused = (): never => { throw new Error('unexpected picker'); };
  const bridge = new CommandBridge((event) => events.push(event), () => {}, options.register === 'btw' ? {
    openSide: unused, displayPickerEvent: unused, statusPickerEvent: unused, modelPickerEvent: unused,
    permissionPickerEvent: unused, rewindPickerEvent: unused, expandEvent: unused, screenModeEvent: unused,
  } : undefined);
  const dispose = bridge.install(
    {
      commands,
      agentPresets: presets,
      workingDirectory: { ensure: async () => '/work' },
      on: () => () => false,
    },
    agent as unknown as Agent,
  );
  bindTestWindow(state, { commandBridge: bridge });
  bindTestWindow(state, { handle: { agent } as never });
  const services: Record<string, unknown> = {
    commands,
    agentPresets: presets,
    workingDirectory: { ensure: async () => '/work' },
    attachments: {
      saveImages: async (inputs: readonly unknown[]) =>
        inputs.map((_input, index) => ({
          attachmentId: `sha256:img-${index}`,
          mediaType: 'image/png',
          bytes: 3,
          width: 1,
          height: 1,
        })),
    },
    llm: {
      resolveModelInfo: async () => ({ inputModalities: ['text', 'image'] }),
    },
  };
  ctx.get = ((name: string) => services[name]) as never;
  return {
    ctx,
    agent,
    state,
    events,
    messages,
    executed,
    async close() {
      dispose();
      await ctx.fiber.dispose();
    },
  };
}

test('direct side image submission waits for rejection and restores the source draft', async () => {
  const h = await harness({ skillFound: false, register: 'btw' });
  let reject!: (error: Error) => void;
  const pending = new Promise<void>((_, fail) => { reject = fail; });
  let submitted: unknown;
  h.state.sideChats = { submitFromMain: (_agent: Agent, action: unknown) => {
    submitted = action;
    return pending;
  } } as unknown as RuntimeState['sideChats'];
  try {
    const image = { mediaType: 'image/png', data: 'AA==' };
    handleAction(h.ctx, {} as PluginConfig, h.state, logger, {
      type: 'command-submit', line: '/btw image question', attempt: 1, submissionId: 'side-image', images: [image],
    });
    await settle();
    assert.ok(submitted, 'question reaches the side submission path');
    assert.equal(receipts(h.events, 'image-submit-accepted', 'side-image').length, 0);
    assert.equal(receipts(h.events, 'image-submit-rejected', 'side-image').length, 0);
    reject(new Error('side model does not support images'));
    await settle();
    const rejected = receipts(h.events, 'image-submit-rejected', 'side-image');
    assert.equal(rejected.length, 1);
    assert.match(JSON.stringify(rejected[0]!.payload), /side model does not support images/);
    assert.notEqual((rejected[0]!.payload as { restore?: boolean }).restore, false);
    assert.notEqual((rejected[0]!.payload as { restoreText?: boolean }).restoreText, false);
    assert.equal(h.messages.length, 0);
  } finally {
    await h.close();
  }
});

test('cancelling a staged direct question restores only its source composer', async () => {
  const parent = await harness({ skillFound: false });
  const child = await harness({ skillFound: false });
  try {
    for (const images of [[], [{ mediaType: 'image/png', data: 'AA==' }]]) {
      const id = images.length ? 'cmd-image' : 'cmd-text';
      submitOrdinaryUserMessage(child.ctx, child.state, logger, child.agent, 'question', images, id, 'queue', [],
        { state: parent.state, agent: parent.agent, current: () => true });
      const [item] = child.state.submitLane.snapshot();
      assert.ok(item && child.state.submitLane.cancel(item.id));
      await child.state.submitLane.whenIdle();
      const kind = images.length ? 'image-submit-rejected' : 'submission-receipt';
      const [result] = receipts(parent.events, kind, id);
      assert.ok(result);
      const payload = result.payload as { restore?: boolean; acceptance?: string };
      assert.notEqual(payload.restore, false);
      if (!images.length) assert.equal(payload.acceptance, 'not-accepted');
      assert.equal(receipts(child.events, kind, id).length, 0);
    }
    assert.equal(child.messages.length, 0);
  } finally {
    await child.close();
    await parent.close();
  }
});

test('command errors retain the original editable draft', async () => {
  const h = await harness({ skillFound: false, register: 'rename', commandError: true });
  try {
    handleAction(h.ctx, {} as PluginConfig, h.state, logger, {
      type: 'command-submit', line: '/rename test', attempt: 1, submissionId: 'cmd-error',
    });
    await settle();
    const found = receipts(h.events, 'submission-receipt', 'cmd-error');
    assert.equal(found.length, 1);
    assert.equal((found[0]!.payload as { acceptance?: string }).acceptance, 'not-accepted');
    assert.equal((found[0]!.payload as { restore?: boolean }).restore, true);
    assert.equal(h.messages.length, 0);
  } finally {
    await h.close();
  }
});

function receipts(events: PresentationEvent[], kind: string, id: string): PresentationEvent[] {
  return events.filter(
    (event) => event.kind === kind
      && (event.payload as { submissionId?: string }).submissionId === id,
  );
}

test('accepted native skill text submit emits exactly one submission receipt', async () => {
  const h = await harness({ skillFound: true });
  try {
    handleAction(h.ctx, {} as PluginConfig, h.state, logger, {
      type: 'command-submit',
      line: '/demo-skill',
      attempt: 1, submissionId: 'cmd-skill-text',
    });
    await settle();
    await h.state.submitLane.whenIdle();
    assert.equal(h.messages.length, 1, 'one ordinary user message');
    const found = receipts(h.events, 'submission-receipt', 'cmd-skill-text');
    assert.equal(found.length, 1, 'one receipt');
    assert.equal((found[0]!.payload as { acceptance?: string }).acceptance, 'accepted');
    assert.equal((found[0]!.payload as { submitted?: boolean }).submitted, true);
  } finally {
    await h.close();
  }
});

test('true unknown restores its draft; registered commands settle without a message', async () => {
  {
    const h = await harness({ skillFound: false });
    try {
      handleAction(h.ctx, {} as PluginConfig, h.state, logger, {
        type: 'command-submit',
        line: '/not-a-skill 复核这段草稿',
        attempt: 1, submissionId: 'cmd-unknown',
      });
      await settle();
      await h.state.submitLane.whenIdle();
      assert.equal(h.messages.length, 0, 'unknown is never a model message');
      const found = receipts(h.events, 'submission-receipt', 'cmd-unknown');
      assert.equal(found.length, 1);
      assert.match(JSON.stringify(found[0]!.payload), /not-accepted/);
      assert.equal((found[0]!.payload as { submitted?: boolean }).submitted, undefined);
    } finally {
      await h.close();
    }
  }
  {
    const h = await harness({ skillFound: true, register: 'demo-skill' });
    try {
      handleAction(h.ctx, {} as PluginConfig, h.state, logger, {
        type: 'command-submit',
        line: '/demo-skill',
        attempt: 1, submissionId: 'cmd-registered',
      });
      await settle();
      await h.state.submitLane.whenIdle();
      assert.deepEqual(h.executed, ['/demo-skill'], 'current registered command wins');
      assert.equal(h.messages.length, 0, 'registered command never reaches the model');
      const found = receipts(h.events, 'submission-receipt', 'cmd-registered');
      assert.equal(found.length, 1);
      assert.equal((found[0]!.payload as { acceptance?: string }).acceptance, 'accepted');
      assert.equal((found[0]!.payload as { submitted?: boolean }).submitted, undefined);
    } finally {
      await h.close();
    }
  }
});

test('lookup failure marks the recoverable text receipt', async () => {
  const h = await harness({ skillFound: false, lookupFails: true });
  try {
    handleAction(h.ctx, {} as PluginConfig, h.state, logger, {
      type: 'command-submit',
      line: '/demo-skill',
      attempt: 1, submissionId: 'cmd-lookup-text',
    });
    await settle();
    await h.state.submitLane.whenIdle();
    assert.equal(h.messages.length, 0, 'lookup failure never calls the model');
    const found = receipts(h.events, 'submission-receipt', 'cmd-lookup-text');
    assert.equal(found.length, 1);
    const payload = found[0]!.payload as { acceptance?: string; restore?: boolean; submitted?: boolean };
    assert.equal(payload.acceptance, 'not-accepted');
    assert.equal(payload.restore, true);
    assert.equal(payload.submitted, undefined);
  } finally {
    await h.close();
  }
});

test('skill image receipts use matching ids and identify accepted messages', async () => {
  {
    const h = await harness({ skillFound: true });
    try {
      handleAction(h.ctx, {} as PluginConfig, h.state, logger, {
        type: 'command-submit',
        line: '/demo-skill',
        images: [{ mediaType: 'image/png', data: 'aGk=' }],
        attempt: 1, submissionId: 'cmd-skill-image-ok',
      });
      await settle();
      await h.state.submitLane.whenIdle();
      assert.equal(h.messages.length, 1);
      const found = receipts(h.events, 'image-submit-accepted', 'cmd-skill-image-ok');
      assert.equal(found.length, 1);
      assert.equal((found[0]!.payload as { submitted?: boolean }).submitted, true);
    } finally {
      await h.close();
    }
  }
  {
    const h = await harness({ skillFound: false, lookupFails: true });
    try {
      handleAction(h.ctx, {} as PluginConfig, h.state, logger, {
        type: 'command-submit',
        line: '/demo-skill',
        images: [{ mediaType: 'image/png', data: 'aGk=' }],
        attempt: 1, submissionId: 'cmd-skill-image-fail',
      });
      await settle();
      await h.state.submitLane.whenIdle();
      assert.equal(h.messages.length, 0);
      const found = receipts(h.events, 'image-submit-rejected', 'cmd-skill-image-fail');
      assert.equal(found.length, 1);
      assert.equal((found[0]!.payload as { submitted?: boolean }).submitted, undefined);
    } finally {
      await h.close();
    }
  }
});

test('planted /login parameter never enters retained history or event payloads', async () => {
  const secret = 'sk-fixture-0';
  const h = await harness({ skillFound: false, lookupFails: true });
  try {
    handleAction(h.ctx, {} as PluginConfig, h.state, logger, {
      type: 'command-submit',
      line: `/login ${secret}`,
      attempt: 1, submissionId: 'cmd-login-fail',
    });
    await settle();
    await h.state.submitLane.whenIdle();
    const found = receipts(h.events, 'submission-receipt', 'cmd-login-fail');
    assert.equal(found.length, 1);
    assert.equal((found[0]!.payload as { submitted?: boolean }).submitted, undefined);
    const serialized = JSON.stringify(h.events);
    assert.ok(!serialized.includes(secret), 'no event payload retains the parameter');
  } finally {
    await h.close();
  }
});

test('residual command action during an input freeze settles text and image pending copies', async () => {
  {
    const h = await harness({ skillFound: true });
    try {
      h.state.inputStopped = true;
      handleAction(h.ctx, {} as PluginConfig, h.state, logger, {
        type: 'command-submit',
        line: '/demo-skill',
        attempt: 1, submissionId: 'cmd-frozen-text',
      });
      const found = receipts(h.events, 'submission-receipt', 'cmd-frozen-text');
      assert.equal(found.length, 1, 'text pending is settled by id');
      assert.equal((found[0]!.payload as { acceptance?: string }).acceptance, 'not-accepted');
      assert.equal(h.messages.length, 0);
    } finally {
      await h.close();
    }
  }
  {
    const h = await harness({ skillFound: true });
    try {
      h.state.inputStopped = true;
      handleAction(h.ctx, {} as PluginConfig, h.state, logger, {
        type: 'command-submit',
        line: '/demo-skill',
        images: [{ mediaType: 'image/png', data: 'aGk=' }],
        attempt: 1, submissionId: 'cmd-frozen-image',
      });
      const found = receipts(h.events, 'image-submit-rejected', 'cmd-frozen-image');
      assert.equal(found.length, 1, 'image pending is settled and restorable by id');
      assert.equal(h.messages.length, 0);
    } finally {
      await h.close();
    }
  }
});

test('frozen secret-bearing action settles redacted pending copies without the parameter', async () => {
  const secret = 'sk-fixture-1';
  {
    const h = await harness({ skillFound: true });
    try {
      h.state.inputStopped = true;
      handleAction(h.ctx, {} as PluginConfig, h.state, logger, {
        type: 'command-submit',
        line: `/login ${secret}`,
        images: [{ mediaType: 'image/png', data: 'aGk=' }],
        attempt: 1, submissionId: 'cmd-frozen-login-image',
      });
      const found = receipts(h.events, 'image-submit-rejected', 'cmd-frozen-login-image');
      assert.equal(found.length, 1, 'image pending settled by id');
      assert.equal((found[0]!.payload as { restore?: boolean }).restore, false);
      assert.ok(!JSON.stringify(h.events).includes(secret), 'no parameter in any event');
    } finally {
      await h.close();
    }
  }
  {
    const h = await harness({ skillFound: true });
    try {
      h.state.inputStopped = true;
      handleAction(h.ctx, {} as PluginConfig, h.state, logger, {
        type: 'command-submit',
        line: `/logout ${secret}`,
        attempt: 1, submissionId: 'cmd-frozen-logout-text',
      });
      const found = receipts(h.events, 'submission-receipt', 'cmd-frozen-logout-text');
      assert.equal(found.length, 1, 'text pending settled by id');
      assert.equal((found[0]!.payload as { restore?: boolean }).restore, false);
      assert.ok(!JSON.stringify(h.events).includes(secret), 'no parameter in any event');
    } finally {
      await h.close();
    }
  }
});

test('preset identity change clears and refetches only the new preset catalog', async () => {
  const events: PresentationEvent[] = [];
  let preset = 'preset-a';
  const registries: Record<string, SkillRegistryLike> = {
    'preset-a': {
      list: async () => [{ name: 'alpha', description: 'A', invocation: { userInvocable: true } }],
      get: async () => undefined,
    },
    'preset-b': {
      list: async () => [{ name: 'beta', description: 'B', invocation: { userInvocable: true } }],
      get: async () => undefined,
    },
  };
  const presets: AgentPresetsLike = {
    serviceFor: () => registries[preset],
    composedPreset: () => preset,
  };
  const bridge = new CommandBridge((event) => events.push(event), () => {});
  const agent = { id: 'agent-preset', ctx: new Context() } as unknown as Agent;
  const dispose = bridge.install(
    {
      commands: { list: () => [], register: () => () => {}, execute: async () => undefined },
      agentPresets: presets,
      workingDirectory: { ensure: async () => '/work' },
      on: () => () => false,
    },
    agent,
  );
  try {
    await settle();
    const first = events.filter((event) => event.kind === 'skills').at(-1);
    assert.deepEqual(
      (first!.payload as { skills?: Array<{ name: string }> }).skills?.map((skill) => skill.name),
      ['alpha'],
    );

    preset = 'preset-b';
    bridge.invalidateSkillCatalog();
    await settle();
    const last = events.filter((event) => event.kind === 'skills').at(-1);
    assert.deepEqual(
      (last!.payload as { skills?: Array<{ name: string }> }).skills?.map((skill) => skill.name),
      ['beta'],
      'the new preset catalog replaces the old identity',
    );
    assert.ok(
      events.some((event) => event.kind === 'skills'
        && (event.payload as { skills?: unknown[] }).skills?.length === 0),
      'the old identity is cleared before the refetch',
    );
  } finally {
    dispose();
  }
});

test('a queued skill image dropped by an input freeze is not submitted', async () => {
  const h = await harness({ skillFound: true });
  try {
    let release!: () => void;
    const held = new Promise<void>((resolve) => { release = resolve; });
    h.state.submitLane.enqueue(() => true, () => held, () => assert.fail('no error expected'));

    handleAction(h.ctx, {} as PluginConfig, h.state, logger, {
      type: 'command-submit',
      line: '/demo-skill',
      images: [{ mediaType: 'image/png', data: 'aGk=' }],
      attempt: 1, submissionId: 'cmd-skill-image-frozen-queued',
    });
    // Let the host resolve the skill and queue the image submission behind the
    // held lane slot; the freeze then happens with the image still queued.
    await settle();
    h.state.inputStopped = true;
    release();
    await h.state.submitLane.whenIdle();

    assert.equal(h.messages.length, 0, 'the dropped skill image never reaches the model');
    const found = receipts(h.events, 'image-submit-rejected', 'cmd-skill-image-frozen-queued');
    assert.equal(found.length, 1, 'exactly one image rejection');
    const payload = found[0]!.payload as { reason?: string; submitted?: boolean };
    assert.equal(payload.submitted, undefined);
    assert.ok((payload.reason ?? '').length > 0, 'the reject carries a visible reason');
    assert.equal(found[0]!.sessionId, h.state.session?.id, 'the receipt is addressed to its source session');
    assert.deepEqual(h.state.submitLane.snapshot(), [], 'tracking drains after the receipt');
  } finally {
    await h.close();
  }
});
