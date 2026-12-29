/**
 * a host-resolved head skill rides the ordinary submission funnel.
 *
 * The Rust action carries the slash line plus any image chips. The host must
 * resolve current commands first, then the current user-invocable skill, and
 * only then reuse the ordinary submit path (admission / SubmitLane / receipts).
 * Unknown head slashes with images are rejected back to the composer, never
 * silently sent as text.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { Context } from '@deepseek-ai/cordis';
import type { Logger } from '@deepseek-ai/cordis';
import { testSession } from './helpers/session.js';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { PluginConfig, PresentationEvent } from '../src/types.js';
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

async function harness(options: { skillFound: boolean; lookupFails?: boolean }) {
  const ctx = new Context();
  const session = await testSession(ctx, `df04-${options.skillFound ? 'skill' : options.lookupFails === true ? 'unavailable' : 'unknown'}`);
  const events: PresentationEvent[] = [];
  const messages: Array<{ id: string; content: unknown[] }> = [];
  const agent = {
    id: 'agent-1',
    ctx,
    session,
    status: 'idle',
    followup: (message: { id: string; content: unknown[] }) => messages.push(message),
    steer: (message: { id: string; content: unknown[] }) => messages.push(message),
  } as unknown as Agent;
  const registered = new Map<string, { name: string; description: string }>();
  const commands: CommandRuntimeLike = {
    list: () => [...registered.values()],
    register: (definition) => {
      registered.set(definition.name, definition as never);
      return () => registered.delete(definition.name);
    },
    execute: async () => undefined,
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
  const commandsService = commands;
  const bridge = new CommandBridge((event) => events.push(event), () => {});
  const dispose = bridge.install(
    {
      commands: commandsService,
      agentPresets: presets,
      workingDirectory: { ensure: async () => '/work' },
      on: () => () => false,
    },
    agent as unknown as Agent,
  );
  bindTestWindow(state, { commandBridge: bridge });
  bindTestWindow(state, { handle: { agent } as never });
  const services: Record<string, unknown> = {
    commands: commandsService,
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
    state,
    agent,
    events,
    messages,
    dispose,
    async close() {
      dispose();
      await ctx.fiber.dispose();
    },
  };
}

test('head skill with an image chip reuses ordinary admission + SubmitLane', async () => {
  const h = await harness({ skillFound: true });
  try {
    handleAction(
      h.ctx,
      {} as PluginConfig,
      h.state,
      logger,
      {
        type: 'command-submit',
        line: '/demo-skill',
        images: [{ mediaType: 'image/png', data: 'aGk=' }],
        attempt: 1, submissionId: 'cmd-img-1',
      },
    );
    await settle();
    await h.state.submitLane.whenIdle();

    assert.equal(h.messages.length, 1, 'exactly one ordinary user message');
    const content = h.messages[0]!.content;
    assert.ok(
      content.some((block) => (block as { type?: string }).type === 'image'),
      'image block rides the ordinary path',
    );
    assert.ok(
      content.some(
        (block) => (block as { type?: string }).type === 'text'
          && (block as { text?: string }).text === '/demo-skill',
      ),
      'the native gesture text is preserved',
    );
    const accepted = h.events.filter(
      (event) => event.kind === 'image-submit-accepted'
        && (event.payload as { submissionId?: string }).submissionId === 'cmd-img-1',
    );
    assert.equal(accepted.length, 1, 'existing image receipt flow is reused');
    const payload = accepted[0]!.payload;
    assert.ok(payload && typeof payload === 'object' && !Array.isArray(payload));
    assert.equal(payload.recipient, h.agent.session.id);
    assert.ok(h.messages[0]!.id);
    assert.equal(payload.messageId, h.messages[0]!.id);
  } finally {
    await h.close();
  }
});


test('a thrown skill lookup keeps the text draft and never calls the model', async () => {
  const h = await harness({ skillFound: false, lookupFails: true });
  try {
    handleAction(
      h.ctx,
      {} as PluginConfig,
      h.state,
      logger,
      { type: 'command-submit', line: '/demo-skill', attempt: 1, submissionId: 'cmd-text-1' },
    );
    await settle();
    await h.state.submitLane.whenIdle();
    assert.equal(h.messages.length, 0, 'lookup failure is not a model message');
    const receipt = h.events.find(
      (event) => event.kind === 'submission-receipt'
        && (event.payload as { submissionId?: string }).submissionId === 'cmd-text-1',
    );
    assert.ok(receipt, 'the text handshake is answered');
    assert.equal((receipt.payload as { acceptance?: string }).acceptance, 'not-accepted');
    assert.equal((receipt.payload as { restore?: boolean }).restore, true);
    assert.ok(
      h.events.some(
        (event) => event.kind === 'command_result'
          && String((event.payload as { text?: string }).text).includes('技能目录暂不可读取'),
      ),
      'the unavailability is visible',
    );
  } finally {
    await h.close();
  }
});


test('a thrown skill lookup keeps image chips recoverable', async () => {
  const h = await harness({ skillFound: false, lookupFails: true });
  try {
    handleAction(
      h.ctx,
      {} as PluginConfig,
      h.state,
      logger,
      {
        type: 'command-submit',
        line: '/demo-skill',
        images: [{ mediaType: 'image/png', data: 'aGk=' }],
        attempt: 1, submissionId: 'cmd-img-3',
      },
    );
    await settle();
    await h.state.submitLane.whenIdle();
    assert.equal(h.messages.length, 0);
    const rejected = h.events.find(
      (event) => event.kind === 'image-submit-rejected'
        && (event.payload as { submissionId?: string }).submissionId === 'cmd-img-3',
    );
    assert.ok(rejected, 'image handshake restores the draft+chips');
    assert.match(String((rejected.payload as { reason?: string }).reason), /技能目录暂不可读取/);
  } finally {
    await h.close();
  }
});

test('unknown head slash with images is rejected back, never sent as text', async () => {
  const h = await harness({ skillFound: false });
  try {
    handleAction(
      h.ctx,
      {} as PluginConfig,
      h.state,
      logger,
      {
        type: 'command-submit',
        line: '/not-a-skill',
        images: [{ mediaType: 'image/png', data: 'aGk=' }],
        attempt: 1, submissionId: 'cmd-img-2',
      },
    );
    await settle();
    await h.state.submitLane.whenIdle();
    assert.equal(h.messages.length, 0, 'unknown never becomes a model message');
    const rejected = h.events.filter(
      (event) => event.kind === 'image-submit-rejected'
        && (event.payload as { submissionId?: string }).submissionId === 'cmd-img-2',
    );
    assert.equal(rejected.length, 1, 'the composer gets its draft+chips back');
    assert.ok(
      h.events.some(
        (event) => event.kind === 'command_result'
          && String((event.payload as { text?: string }).text).includes('未知命令'),
      ),
      'the existing unknown-command feedback remains',
    );
  } finally {
    await h.close();
  }
});
