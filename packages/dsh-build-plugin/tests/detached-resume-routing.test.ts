import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle, AgentRegistry, ModelSelection } from '@deepseek-ai/dsh-agent';
import { ReasoningEffortId } from '@deepseek-ai/dsh-llm';

import { createOrResumeAgent } from '../src/index.js';
import type { PluginConfig } from '../src/types.js';
import { testAgentModel } from './helpers/window.js';

const config = { batchDelayMs: 1 } as PluginConfig;
const logger = { info() {}, warn() {} } as unknown as Logger;
const defaultSelection = {
  provider: 'default-provider',
  model: 'default-model',
  reasoningEffort: ReasoningEffortId('low'),
};

function handleFor(selection?: ModelSelection): AgentHandle {
  return { agent: { model: testAgentModel({ current: selection }) } } as unknown as AgentHandle;
}

function harness(resume: AgentRegistry['resume']) {
  const created: Array<Parameters<AgentRegistry['create']>[0]> = [];
  const ctx = {
    get(name: string): unknown {
      switch (name) {
        case 'agentDefaultModel': return { currentSelection: () => defaultSelection };
        case 'agents': return {
          resume,
          create: async (request: Parameters<AgentRegistry['create']>[0]) => {
            created.push(request);
            return handleFor(defaultSelection);
          },
        };
        case 'sessions':
        case 'sessionQuery':
          assert.fail('The host owns restoration of Session model selections');
        default:
          return undefined;
      }
    },
  } as unknown as Context;
  return { ctx, created };
}

test('detached resume supplies default options but uses the host-restored selection unchanged', async () => {
  const auto = { provider: 'session-provider', model: 'session-model' };
  const resumed = handleFor(auto);
  const { ctx, created } = harness(async (request) => {
    assert.equal(request.resumeSessionId, 'session-detached');
    assert.deepEqual(request.agentOptions, defaultSelection);
    return resumed;
  });
  const handle = await createOrResumeAgent(ctx, config, logger, 'session-detached');
  assert.equal(handle, resumed);
  assert.deepEqual(handle.agent.model.current(), auto);
  assert.deepEqual(created, []);
});

test('strict resume failure propagates without creating a session', async () => {
  const { ctx, created } = harness(async () => { throw new Error('SessionAlreadyOwnedError'); });
  await assert.rejects(
    createOrResumeAgent(ctx, config, logger, 'session-busy', true),
    /SessionAlreadyOwnedError/,
  );
  assert.deepEqual(created, []);
});

test('non-strict resume failure creates a new session from the profile default, including effort', async () => {
  const { ctx, created } = harness(async () => { throw new Error('SessionAlreadyOwnedError'); });
  const handle = await createOrResumeAgent(ctx, config, logger, 'session-failed');
  assert.equal(created.length, 1);
  assert.deepEqual(created[0]?.agentOptions, defaultSelection);
  assert.deepEqual(handle.agent.model.current(), defaultSelection);
});
