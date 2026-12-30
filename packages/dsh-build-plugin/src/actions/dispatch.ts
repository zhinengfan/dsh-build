import type { Context, Logger } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { PluginConfig, TuiAction } from '../types.js';
import type { RuntimeState } from '../runtime/state.js';
import { handleWorkSurfaceAction, handleWindowNoticeAction, handleConfirmationAction, handleResyncAction, handleTerminalAction } from './surfaces.js';
import { handleSubmitAction, handleComposerUtilityAction, handleCommandSubmissionAction } from './composer.js';
import { handleQueueRowAction, handleQueueBulkAction, handleCancelAction } from './queue.js';
import { handlePickerAction, handleAgentPresetAction } from './pickers.js';
import { handleForkAction, handleResumeOrRewindAction } from './session.js';
import { handleModelPickerAction } from './model.js';
import { t } from '../i18n.js';
import { requestQuit } from '../pickers.js';
import { showReleasedWindow } from '../runtime/session-release.js';
import { switchIntoSession } from '../runtime/session-transition.js';
import { pushControlNew } from '../runtime/window-control.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';

// Preset actions take precedence over the six groups below.
export function dispatchAction(
  ctx: Context,
  config: PluginConfig,
  state: RuntimeState,
  logger: Logger,
  action: TuiAction,
  agent: Agent | null,
): void {
  if (state.releasedWindow && !agent && action.type === 'command-submit') {
    // There is no command registry owner left. Only navigation and process
    // exit remain available, and no command is handed to another driver.
    const line = action.line.trim();
    let accepted = true;
    if ((line === '/quit' || line === '/exit') && !action.files?.length && !action.images?.length) {
      requestQuit(ctx, state, logger, action.values);
    } else if (line === '/resume' || line === '/sessions') {
      showReleasedWindow(ctx, state, logger);
    } else if (line === '/new' || line === '/clear') {
      void switchIntoSession(ctx, config, state, logger, undefined, undefined, action.values);
    } else accepted = false;
    if (action.submissionId) pushControlNew(state, {
      seq: RESYNC_CONTROL_SEQ, kind: 'submission-receipt', control: true,
      payload: {
        submissionId: action.submissionId, attempt: action.attempt ?? 1, instance: state.releasedWindow.instance,
        ...(accepted ? { acceptance: 'accepted' } : { acceptance: 'not-accepted', reason: t('resume.exit_only') }),
      },
    });
    return;
  }
  if (handleAgentPresetAction(ctx, state, action, agent)) return;
  if (handleActionStage1(ctx, config, state, logger, action, agent)) return;
  if (handleActionStage2(ctx, config, state, logger, action, agent)) return;
  if (handleActionStage3(ctx, config, state, logger, action, agent)) return;
  if (handleActionStage4(ctx, config, state, logger, action, agent)) return;
  if (handleActionStage5(ctx, config, state, logger, action, agent)) return;
  handleActionStage6(ctx, config, state, logger, action, agent);
}

// Existing stage entry points preserve the ordered groups and their handled flag.
export function handleActionStage1(
  ctx: Context,
  _config: PluginConfig,
  state: RuntimeState,
  logger: Logger,
  action: TuiAction,
  agent: Agent | null,
): boolean {
  return handleWorkSurfaceAction(ctx, state, logger, action)
    || handleSubmitAction(ctx, state, logger, action, agent)
    || handleQueueRowAction(state, action);
}

export function handleActionStage2(
  ctx: Context,
  _config: PluginConfig,
  state: RuntimeState,
  logger: Logger,
  action: TuiAction,
  agent: Agent | null,
): boolean {
  return handleQueueBulkAction(state, logger, action)
    || handleComposerUtilityAction(ctx, state, logger, action, agent)
    || handleCancelAction(state, logger, action, agent);
}

export function handleActionStage3(
  _ctx: Context,
  _config: PluginConfig,
  state: RuntimeState,
  logger: Logger,
  action: TuiAction,
  _agent: Agent | null,
): boolean {
  return handleWindowNoticeAction(logger, action)
    || handleConfirmationAction(state, logger, action)
    || handleResyncAction(state, action);
}

export function handleActionStage4(
  ctx: Context,
  config: PluginConfig,
  state: RuntimeState,
  logger: Logger,
  action: TuiAction,
  _agent: Agent | null,
): boolean {
  return handleCommandSubmissionAction(ctx, state, logger, action)
    || handlePickerAction(ctx, state, logger, action)
    || handleForkAction(ctx, config, state, logger, action);
}

export function handleActionStage5(
  ctx: Context,
  config: PluginConfig,
  state: RuntimeState,
  logger: Logger,
  action: TuiAction,
  _agent: Agent | null,
): boolean {
  return handleResumeOrRewindAction(ctx, config, state, logger, action);
}

export function handleActionStage6(
  ctx: Context,
  _config: PluginConfig,
  state: RuntimeState,
  logger: Logger,
  action: TuiAction,
  agent: Agent | null,
): boolean {
  if (handleModelPickerAction(ctx, state, logger, action)
    || handleTerminalAction(ctx, state, logger, action, agent)) return true;
  // Merge-extensible action space — never assertNever.
  logger.warn(`[dsh-build-tui] unknown TuiAction: ${JSON.stringify(action)}`);
  return true;
}
