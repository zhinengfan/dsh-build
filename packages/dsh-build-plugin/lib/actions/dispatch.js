import { handleWorkSurfaceAction, handleWindowNoticeAction, handleConfirmationAction, handleResyncAction, handleTerminalAction } from './surfaces.js';
import { handleSubmitAction, handleComposerUtilityAction, handleCommandSubmissionAction } from './composer.js';
import { handleQueueRowAction, handleQueueBulkAction, handleCancelAction } from './queue.js';
import { handlePickerAction, handleAgentPresetAction } from './pickers.js';
import { handleForkAction, handleResumeOrRewindAction } from './session.js';
import { handleModelPickerAction } from './model.js';
// Preset actions take precedence over the six groups below.
export function dispatchAction(ctx, config, state, logger, action, agent) {
    if (handleAgentPresetAction(ctx, state, action, agent))
        return;
    if (handleActionStage1(ctx, config, state, logger, action, agent))
        return;
    if (handleActionStage2(ctx, config, state, logger, action, agent))
        return;
    if (handleActionStage3(ctx, config, state, logger, action, agent))
        return;
    if (handleActionStage4(ctx, config, state, logger, action, agent))
        return;
    if (handleActionStage5(ctx, config, state, logger, action, agent))
        return;
    handleActionStage6(ctx, config, state, logger, action, agent);
}
// Existing stage entry points preserve the ordered groups and their handled flag.
export function handleActionStage1(ctx, _config, state, logger, action, agent) {
    return handleWorkSurfaceAction(ctx, state, logger, action)
        || handleSubmitAction(ctx, state, logger, action, agent)
        || handleQueueRowAction(state, action);
}
export function handleActionStage2(ctx, _config, state, logger, action, agent) {
    return handleQueueBulkAction(state, logger, action)
        || handleComposerUtilityAction(ctx, state, logger, action, agent)
        || handleCancelAction(state, logger, action, agent);
}
export function handleActionStage3(_ctx, _config, state, logger, action, _agent) {
    return handleWindowNoticeAction(logger, action)
        || handleConfirmationAction(state, logger, action)
        || handleResyncAction(state, action);
}
export function handleActionStage4(ctx, config, state, logger, action, _agent) {
    return handleCommandSubmissionAction(ctx, state, logger, action)
        || handlePickerAction(ctx, state, logger, action)
        || handleForkAction(ctx, config, state, logger, action);
}
export function handleActionStage5(ctx, config, state, logger, action, _agent) {
    return handleResumeOrRewindAction(ctx, config, state, logger, action);
}
export function handleActionStage6(ctx, _config, state, logger, action, agent) {
    if (handleModelPickerAction(ctx, state, logger, action)
        || handleTerminalAction(ctx, state, logger, action, agent))
        return true;
    // Merge-extensible action space — never assertNever.
    logger.warn(`[dsh-build-tui] unknown TuiAction: ${JSON.stringify(action)}`);
    return true;
}
//# sourceMappingURL=dispatch.js.map