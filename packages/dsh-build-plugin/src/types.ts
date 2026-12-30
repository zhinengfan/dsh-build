import type { ThemeSetting } from "./config/theme.js";
/**
 * PresentationEvent and TuiAction are the two directions of the in-process
 * bridge. NativeBinding is the plugin-facing interface. NativeAddon in
 * native.ts adds the protocol handshake and one target per control batch.
 */

import type { SelectedFile } from './runtime/command-attachments.js';
import type { AuxiliaryDraft } from './config/auxiliary-model.js';
import type { Volatile } from '@deepseek-ai/cordis';
import type { LanguageSetting } from './config/language.js';
import type { DisplayItemId, DisplayPresetId } from './config/display-catalog.js';
import type { ScopeId } from './config/scopes.js';
import type { JobOutputThrottleSetting, SessionStartupSetting, StartupModeSetting } from './config/schema.js';
import type { StatusItemId } from './config/status-catalog.js';

import type {} from '@deepseek-ai/dsh-llm/types';

declare module '@deepseek-ai/dsh-llm/types' {
  interface MessageSourceMap {
    'dsh-build': { kind: 'dsh-build' };
  }
}

export type NotificationStatus = { orcaHooksActive?: boolean };

/** JSON-safe payload value (DSH guarantees every SessionEvent.data is lossless JSON). */
export type JsonValue = null | boolean | number | string | JsonValue[] | { [key: string]: JsonValue };

/** Presentation kinds derived from DSH SessionEvent types (fold-only mapping). */
export type PresentationKind =
  | 'user_message'
  | 'system_message'
  | 'developer_message'
  | 'workspace_changes'
  | 'assistant_chunk'
  | 'assistant_message'
  | 'tool_call'
  | 'tool_result'
  | 'step'
  | 'turn'
  | 'approval_request'
  | 'approval_decided'
  | 'llm_retry'
  | 'llm_retry_started'
  /**
   * Compaction lifecycle events (start/summary/end/prune), declared-merged
   * into SessionEventMap by the installed host's `@deepseek-ai/dsh-compaction`
   * (0.1.5-rc.1) and recognized via the dsh-session known-event-types catalog
   * (the plugin is not a direct dependent). Each maps to its own kind so
   * the Rust side can project the compaction lifecycle and shadow metadata
   * without a second fold.
   */
  | 'compaction_start'
  | 'compaction_summary'
  | 'compaction_end'
  | 'compaction_prune'
  /**
   * Meta envelope events the Rust fold must DISTINGUISH for (dim meta
   * rows and the session/end-seed orphan resolution). They follow the same
   * dedicated-snake_case-kind pattern as the compaction kinds; the payload
   * stays the verbatim event `data` (no injected envelope fields). All other
   * meta vocabulary (todo/write, approval/policy, command/*, permission/*,
   * sandbox/*) keeps the shared `session_meta` bucket.
   */
  | 'request_header'
  | 'request_context'
  | 'session_end_seed'
  | 'session_meta'
  | 'shell_prompt'
  /**
   * Host-facts: `image/offload` — the budget-driven image-offload
   * projection the host appends when a request exceeded the route image
   * budget and the oldest image occurrences were offloaded. Payload is the
   * verbatim event data `{ targets: [{ seq: number, imageIndexes: number[] }] }`
   * (`seq` points at the offloaded `user/message`/`tool/result` event;
   * `imageIndexes` are depth-first, strictly increasing, counting offloaded
   * blocks too), plus the projector's derived `resolved?: [{ seq, names }]`
   * annotation when the targets' attachment names resolved from the original
   * content (same lossless-derivation discipline as the `step` boundary).
   * Read-only presentation fact — rendered as a dim marker row, never
   * interpreted as compaction or retry state.
   */
  | 'image_offload'
  /**
   * durable job identity records (`job/registered` / `job/settled`,
   * declared-merged into SessionEventMap by the installed host
   * `@deepseek-ai/dsh-jobs`). Payload is the host data verbatim:
   * `{ jobId, owner, kind, label, startedAt, toolCall?: { callId,
   * rootCallId } }` and, for settlement, `{ ...registration, finishedAt,
   * status, cause, producerReported, detail? }`. `owner` is the ORIGINAL
   * owning session (copied history does not transfer ownership);
   * `toolCall.callId` is the exact invocation and `rootCallId` only its
   * ownership lineage. The Rust execution model joins jobs to executions by
   * these ids alone — never by command text, output text or adjacency.
   */
  | 'job_registered'
  | 'job_settled'
  /**
   * Host-facts (MAJOR-1 fix): the read-only placeholder update for
   * a user message whose images were offloaded AFTER the message was already
   * projected (the live path; a replay fold marks the projection inline).
   * Control-only — the log is never rewritten, and the event must not touch
   * the durable seq chain (the original seq is re-reported in the payload).
   * Payload `{ seq: number, content: string }`: `seq` identifies the target
   * `user/message` event, `content` is the re-projected marked text
   * (`[Image N · 已卸载 · <name>]`). Rust updates the existing User node for
   * that seq in place (Minimal's committed scrollback is immutable by design
   * and consumes this silently — the `image_offload` marker row already
   * names the attachment there).
   */
  | 'user_message_update'
  | 'unknown'
  /**
   * Control-only kind: the JS side finished the startup-picker selection
   * and the chat phase begins. The initial session events ride the
   * SAME pushEvents batch right after it (the Rust ingress drains control
   * first, then the durable events).
   */
  | 'chat_start'
  /**
   * Control-only kind: an Ask-User-Question is pending in the TUI (the
   * `ctx.userQuestions` provider bridge). Payload:
   * `{ requestId, questions: [{ id, question, detail?, header?, multiSelect?,
   * options?: [{ label, description? }] }] }`. The answer returns via the
   * `question-answer` action.
   */
  | 'question'
  | 'question_settled'
  | 'plan_review_settled'
  /**
   * Control-only kind: the current `ctx.commands` registry view.
   * Payload:
   * `{ version, commands: [{ name, description, input?: { hint },
   * submitBare?: boolean, takesOverInput?: boolean }] }` — `submitBare` is
   * the presentation metadata (only the permission decoration is
   * annotated): the Rust menu submits the exact bare token on Enter instead
   * of chaining a trailing space; Tab completion and argument input still
   * ride the input hint. `takesOverInput` declares that the command's handler will TAKE OVER input
   * after Enter (opens a modal or starts a transition): Rust buffers
   * printable keys in that window until the owning surface opens or a short
   * deadline returns them to the composer — zero deterministic swallow, and
   * holds (the declaration rides the DTO; Rust keeps no command-name
   * subset). Missing = `false` (old payloads unchanged).
   */
  | 'commands'
  /**
   * Control-only kind: the user-invocable native skill catalog for the current
   * Agent + effective cwd. Payload `{ version, skills: [{ name,
   * description }] }` — presentation rows only; skill invocation stays in the
   * host's public `ctx.skills` / `agent/pre-step` path. Missing/empty means no
   * completable skills (old payloads keep working).
   */
  | 'skills'
  /**
   * Control-only kind: a transient command feedback line (unknown-command
   * hint, apply/copy confirmations, guard hints). Payload:
   * `{ text: string, outcome?: 'success' | 'error' | 'warning' }` —
   * `outcome` drives the Rust ✓/⚠/✗ hint split; absent =
   * neutral (no prefix, gray). Optional — old payloads keep working
   * (向后兼容).
   */
  | 'command_result'
  /** Control-only renderer switch: `{ mode: 'fullscreen' | 'minimal' }`. */
  | 'screen_mode'
  /**
   * Control-only rework: bare `/timeline`. Payload `{}`; Rust owns the
   * guard against its actual current screen mode and produces the persist
   * action only from Fullscreen.
   */
  | 'timeline_toggle'
  /**
   * Control-only rework: readback of a `timeline-toggle` write attempt.
   * Payload `{ outcome: 'saved' | 'overridden' | 'failed' | 'unavailable',
   * enabled: boolean }`; `enabled` is the effective snapshot after the
   * attempt, never a second preference store.
   */
  | 'timeline_result'
  | 'appearance_result'
  /** Control-only Minimal native-scrollback full reprint request. */
  | 'expand'
  /**
   * Control-only kind: the host is rebuilding the missing suffix from the
   * authoritative Session Log. Rust applies the supplied presentation DTOs
   * without treating this envelope as a durable event. */
  | 'resync'
  /**
   * Control-only kind (Phase 2): the resolved effective display config.
   * Payload `{ version: 2, preset: 'default|verbose|debug|custom',
   * items: { id: bool }, minimal: { showTool, showThinking,
   * thinkingCollapsed, showTurn, showStep } }`. `minimal` maps into the
   * Phase 1 `config` visibility; the remaining items feed Fullscreen.
   */
  | 'display_config'
  /**
   * Control-only kind (Phase 2): the resolved effective status-line item
   * selection. Payload `{ version: 2, items: { id: bool } }`.
   */
  | 'status_config'
  /**
   * Control-only kind (Phase 2): open the `/display` picker modal.
   * Payload `{ catalog: { groups: [ { id, label, items: [ { id, label,
   * locked } ] } ] }, current: { preset, items: { id: bool } },
   * scopes: ['session','project','user'], presets: [...] }`.
   * Negative contract: the language / startup-screen / session-startup
   * rows were moved to `/settings`; this event no longer carries
   * `current.language`, `languages`, `current.startupMode`, `startupModes`,
   * `current.sessionStartup` or `sessionStartups`, and the Rust
   * `ConfigPicker` no longer reads or renders them.
   */
  | 'display_picker'
  /**
   * Control-only kind (Phase 2): open the `/status` picker modal.
   * Payload `{ catalog: { groups: [...] }, current: { items: { id: bool } },
   * scopes: [...] }`.
   */
  | 'status_picker'
  /**
   * Control-only kind: open the read-only `/usage` panel. Payload is empty;
   * the panel reads the live `status_snapshot` values (single source).
   */
  | 'mcp_open'
  | 'mcp_snapshot'
  | 'usage'
  /**
   * Open the rewind picker for `/rewind`, `/undo`, or idle Esc Esc.
   * The payload is `{ sourceSessionId: string, projectionRevision: number,
   * turns: [{ turn: number, boundary: number, label: string }] }`.
   * Each row represents a turn with a valid `turn/end` in the Session Log,
   * including aborted and failed turns. An active turn has no row.
   * The boundary includes the selected `turn/end` event. Confirmation
   * returns the boundary via `rewind-apply`. The separate Timeline `f`
   * shortcut uses `pply` and requires a successful turn.
   */
  | 'rewind_picker'
  /**
   * Control-only kind: open the bare `/jump` turn list.
   * Payload is empty; rows/preview/confirm are folded Rust-side from the same
   * turn anchors as the rail. Confirmation is local viewport-only.
   */
  | 'jump_picker'
  /**
   * Control-only kind (Phase 2): current status-line values from the
   * runtime snapshot lane. Payload `{ revision: number, asOfSeq: number,
   * values: { workdir?, gitBranch?, worktree?, gitDirty?, model?, provider?,
   * reasoningEffort?, permissionSandbox?, sessionName?, sessionId?,
   * contextPct?, contextUsed?, contextMax?, contextSystemTokens?,
   * contextToolsTokens?, contextMessageTokens?, cacheHitPct?,
   * cacheReadTokens?, cacheWriteTokens?, turnElapsedMs?, runningTasks?,
   * turns?, steps?, inputTokens?, outputTokens?, tokPerSec?, avgTTFT?,
   * llmTimeMs?, toolTimeMs? } }` — missing fields mean unavailable,
   * the status line hides that item. `cacheReadTokens` / `cacheWriteTokens`
   * are independent: each appears only when every counted provider usage
   * sample reported that optional field (the official projection coerces an
   * omitted field to 0); `cacheHitPct` needs both. Percentages close a
   * near-full non-exact ratio at 99, never at a misleading exact 100.
   */
  | 'status_snapshot'
  /** Model catalog, effort choices and results of a catalog row lookup. */
  | 'model_picker'
  | 'auxiliary_picker'
  /**
   * Control-only kind: the current exact-route model capability for the
   * composer gate + status line. Payload `{ provider: string, model: string,
   * reasoningEffort?: string, capability: 'supported' | 'unsupported' |
   * 'unknown', revision: number }`.
   */
  | 'model_detail'
  /**
   * Control-only kind: open the `/permission` picker modal. Payload
   * `{ revision: number, options: [{ value: string, name: string,
   * description?, sandbox?, approval? }], currentValue: string }`. The
   * confirmation reuses the existing `command-submit` action with
   * `line="/permission <preset>"` — there is no dedicated permission action.
   */
  | 'permission_picker'
  /**
   * Control-only kind : the permission preset RING
   * data plane — same payload shape as `permission_picker`, pushed WITHOUT
   * opening the overlay. The Rust composer builds its Shift+Tab cycle ring
   * from it; every cycle step still applies via the official
   * `command-submit /permission <preset>` channel.
   */
  | 'permission_presets'
  /**
   * Control-only kind: the host admitted an encoded image submitted by
   * the composer (the image handshake, paired with the `submit` action's
   * `submissionId`). Payload `{ submissionId: string }`.
   */
  | 'image-submit-accepted'
  /** Text handoff result, paired by submissionId. Acceptance is observed at
   * the official Inbox/append boundary; unknown never implies success. */
  | 'submission-receipt'
  /**
   * Control-only kind: the host rejected an encoded image submitted by
   * the composer (the image handshake, paired with the `submit` action's
   * `submissionId`). Payload `{ submissionId: string, reason: string }`.
   */
  | 'shell-submit-accepted'
  | 'shell-submit-rejected'
  | 'user_terminal_snapshot'
  | 'user_terminal_output'
  | 'user_terminal_state'
  | 'submission_queue'
  | 'submission_queue_open'
  /**
   * Control-only kind: open the `/resume` session picker
   * overlay. Payload `{ sessions: PickerSession[], prompt: string,
   * revision, frameRevision, snapshotId, notice?: string,
   * tzOffsetMinutes: number, currentSessionId?, currentCwd? }` — the
   * candidate gather reuses
   * `gatherPickerSnapshot` (persistence + live store + archive/pin sets,
   * deduped). `assembleSessionListRows` is THE display-order point: manual
   * pins first (host pin order), then one forest ordered by subtree message
   * activity (`lastActivityTime`, `createdAt` fallback). There is no
   * `allowNewSession` and no "new session" row: `/new` owns creation.
   * Archived rows still ride the payload (`archived: true`) and are filtered
   * by the TUI; pinned rows carry `pinned: true` (the registry-global pin set,
   * fail-open).
   *
   * Order: `assembleSessionListRows` is the only sort authority, and it works
   * from the open's frozen sibling order (`freezeSessionListOrder`): the tree is
   * ordered once by the message activity of the opening moment, then every
   * re-push only rebuilds the pinned section from the current host pin set and
   * the normal forest from those frozen paths. Background activity therefore
   * cannot move a row, unpinning returns the row to its open-time place (not a
   * freshly computed neighbourhood), and a pinned parent's unpinned child rises
   * to a root while the remaining siblings stay adjacent (the forest is rebuilt,
   * not filtered out of a flat DFS array).
   * A session first seen after the open takes a sibling slot ONCE; the
   * assembly hands that model back (`assembleSessionListRowsWithOrder`) and the
   * generator stores it only for an accepted frame, so later arrivals cannot
   * shove an already-listed newcomer around. An unreadable pin/archive getter
   * keeps the last trusted read of the same open, and a degraded persistence
   * sync keeps the rows it last saw: a failed read is never read as
   * "everything is unpinned / gone".
   * `revision` is the action/search token (open + user action re-pushes only);
   * `frameRevision` is the monotonic frame token every push advances, so the
   * TUI can drop a late frame without invalidating in-flight key actions.
   *
   * Scope (位置 filter): every row carries `inCurrentProject` (same project —
   * a Git project is one clone, judged by the shared git common dir, so all of
   * that clone's worktrees agree; different clones never merge even with the
   * same remote; a non-Git project is the current directory itself),
   * `inCurrentWorktree` (the row's own worktree root equals the current one, so
   * the worktree root and its subdirectories match while a sibling worktree of
   * the same clone does not), and that row's own Git detail — `worktreePath`,
   * `gitBranch`, and the `gitStatus` discriminator (`ok` | `not-git` |
   * `detached` | `unknown`). The two scope booleans are `undefined` when the
   * row cannot be attributed (no cwd, deleted path, non-Git where Git is
   * needed, git unavailable, timeout), never a fabricated `false`, so the TUI
   * keeps those rows in "all" only.
   * `projectScopeAvailable` / `projectScopeReason` and
   * `worktreeScopeAvailable` / `worktreeScopeReason` report whether each filter
   * can be offered (`current-cwd-missing` | `current-not-git` (worktree only:
   * a plain directory has no Git worktree) | `git-unavailable` | `unknown`).
   * Ctrl+D includes other drafts in the current scope. Unclassified rows
   * stay visible. The picker sends the selected id and open-life tokens.
   */
  | 'resume_picker'
  | 'workspace_panel'
  | 'resume_workspace'
  /**
   * Control-only kind: open the `/settings` overlay.
   * Payload `{ fields: [{ id, label, kind: 'bool'|'enum', value, options? }],
   * scopes, scope, revision, notice? }` — `fields` order IS the display order.
   * The snapshot distinguishes displayed values and explicit storage values.
   * `config-save` requests are settled by `config_save_result`.
   */
  | 'settings_picker'
  | 'config_save_result'
  /**
   * A complete, versioned replacement for this picker's search annotations.
   * See SearchSnapshot. Only in-scope IDs already held by the picker can match.
   */
  | 'resume_search_results'
  /** Admission/transition has settled; Rust releases its modal input latch. */
  | 'resume_complete'
  /**
   * Control-only kind (freeze contract): the
   * host froze input for a fork/switch transition. Payload
   * `{ requestId: string, reason: 'fork' | 'switch' }`. While held, Rust
   * keeps the composer EDITABLE but submit-class Enter preserves the draft
   * (no clear, no action) with a visible hint. Release contract: only the
   * matching `input_unlock`, or a natural self-heal control
   * (`session_reset` / `chat_start` / `resume_complete`) — no deadlock path.
   */
  | 'input_lock'
  /**
   * Control-only kind: release the input lock.
   * Payload `{ requestId: string }` — a host lock is released only by the id
   * that opened it; a Rust-local latch (armed at the fork/rewind action emit
   * to close the round-trip window) is released by any unlock.
   */
  | 'input_unlock'
  /**
   * Control-only kind: residual-race recovery —
   * a submit/command action that still reached the host while `inputStopped`
   * (it left Rust before the lock arrived, draft already cleared there) is
   * fail-closed VISIBLY and its text queued back into the composer. Payload
   * `{ text: string }`; the Rust side reuses the frame-top draft-restore
   * family (never overwrites newer user input).
   */
  | 'draft_restore'
  | 'diff_picker'
  | 'diff_preview'
  | 'file_reference_results'
  | 'copy_request'
  | 'copy_result'
  | 'terminal_copy'
  | 'composer_quote_result'
  | 'change_preview'
  /** durable whole-list Todo projection (payload is the official `{ todos }`). */
  | 'todo_write'
  /** process-live jobs/subagents snapshot. */
  | 'work_surface_snapshot'
  /** visible failure from a public work-surface seam. */
  | 'work_surface_error'
  /** read-only child transcript. */
  | 'subagent_transcript'
  /** live append to the open read-only child transcript. */
  | 'subagent_transcript_update'
  /**
   * Control-only kind (job-output notifications): one
   * throttled batch of background-job output, read non-consumingly via the
   * official `JobRegistry.readAt` — never a `tool/result`, never a Session
   * Log write (只读通知档). Payload:
   * `{ sessionId, generation, jobId, jobOwner?, jobKind, jobLabel,
   * chunks: [{ at, text, channel?: 'stdout'|'stderr'|'log', gapBefore? }],
   * fromTotal, toTotal, lossy, channels: string[],
   * coalesced?, truncatedHead?, spillPaths?,
   * settled?: { status, detail?, cause, awaited, startedAt?, finishedAt? } }`.
   * `jobOwner` is the job's ORIGINAL owning SessionId (the registry's
   * `JobView.owner`); the Rust model uses it to mark inherited history and
   * never transfers parent job controls. `chunks` are verbatim host
   * `JobChunk` shapes (Rust stitches consecutive same-channel chunks into
   * logical lines and renders channel tags and `gapBefore` omission lines;
   * the summary "+N 行" is derived there, so no line count rides the wire);
   * `fromTotal`/`toTotal` are the read cursor coordinates of this batch;
   * `channels` feed the collapsed summary row; `coalesced` counts output
   * pulses merged by the throttle (absent = 1); `truncatedHead` marks a
   * render-cap tail-keep (head chunks dropped, a single oversized chunk keeps
   * its own tail); `spillPaths` is presence-only (the contract surfaces
   * existence, no open entry); `settled` rides the final flush. Rust folds
   * every batch into the ONE primary execution node selected by the durable
   * job/call relation (never a node per batch), or — when no call relation
   * is durable — one standalone task node keyed by the real jobId.
   */
  | 'job_output'
  /** Non-consuming retained output for one open job detail, scoped by requestId. */
  | 'job_detail_output'
  /**
   * Control-only kind (`/login`): ONE FULL
   * login-surface snapshot per state change — Rust drops frames whose
   * `revision` is below the current one and never merges increments.
   * Payload `{ revision, phase: 'listing' | 'prompting' | 'waiting_browser' |
   * 'completing' | 'closed', title?, list?, prompt?, browser?, completing?,
   * settled? }` — exactly the section matching `phase` is present
   * (`phase !== 'listing'` → `list` absent, and so on; Rust dispatches on
   * `phase` alone). `list.rows[].id` is the stable row identity (derived from
   * `{provider, source, refOrKey, method?}`, session-stable across frames —
   * see `src/login.ts`); Rust echoes it verbatim in `login-select`.
   * Invariants (contract §1): `prompt.kind === 'secret'` renders per-character
   * `•` Rust-side and that value may travel back ONCE via `login-answer`;
   * snapshots NEVER carry secret plaintext, secret suffix fragments, or any
   * credential beyond a full URL; after a `settled` frame Rust closes the
   * overlay and the same wording rides one `command_result` line.
   */
  | 'login_attempt';

/**
 * One presentation event delivered to the Rust TUI.
 *
 * - `seq` mirrors the DSH session-log seq (contiguity contract, `seq = log.length`).
 *   Control events are NOT log entries: every control kind carries the
 *   `RESYNC_CONTROL_SEQ` sentinel (`0xffffffff`) instead of a durable seq, and
 *   the Rust side must not treat them as durable input.
 * - `time` mirrors the DSH session-event envelope `time` (Unix epoch
 *   milliseconds, JS number — 2026-era timestamps are far below 2^53).
 *   Present verbatim when the envelope carries it; absent on older logs.
 *   Control events have no envelope `time` and never set it.
 * - `sourceEventSeqs` mirrors the DSH session-event envelope
 *   `sourceEventSeqs` (surface events only; the DSH union exposes the field
 *   conditionally, so the fold defensive-extracts it). Present verbatim when
 *   the envelope carries it; absent otherwise. Control events never set it.
 * - `payload` is the DSH event `data` folded verbatim — never coalesced into a
 *   second message state (single source of truth: fold only). Streaming projections
 *   (`assistant_chunk`) carry `{ text, thinking? }` full-text replace
 *   semantics; `assistant_message` carries `{ content, thinking? }`. The one
 *   intentional, lossless derivation is `step`: DSH's `step/start` and
 *   `step/end` have otherwise-identical data shapes, so the fold adds
 *   `{ boundary: 'start' | 'end' }` from the authoritative event envelope
 *   (`event-fold.ts`) so the shared model can rotate live Assistant/Thinking
 *   identity between multiple steps in one turn.
 * - `surfaceOp?` mirrors the DSH session-event envelope `surfaceOp` for the
 *   three surface kinds (user/assistant/tool). `{ op: 'replace', startSeq,
 *   endSeq }` (compaction; renamed from `start`/`end` in 0.1.5-rc.1) is
 *   forwarded so the Rust side can emit the
 *   "surface replaced" marker and append the new version — never clear/reprint.
 * - `control?: true` marks non-durable control signals (config, picker,
 *   question/command bridges, screen-mode/expand, or resync); they do not
 *   advance the durable Session Log sequence watermark.
 * - `transient?: true` marks a process-live projection that has no durable log
 *   seq at all: DSH 0.1.5 streams assistant text over the
 *   `agent/assistant-stream` bus event instead of appending `assistant/chunk`
 *   log events. `seq` is then only a render-ordering hint (the current durable
 *   watermark).
 */
/**
 * presentation-only classification of one event's source/purpose.
 *
 * The meaning is computed ONCE in TS from public structured facts
 * (`message.source.kind` / `form`, or the dedicated event type). Rust never
 * derives a class from text, event-name prefixes or host vocabulary; it only
 * builds one presentation node from these fields and applies the `/display`
 * item gate named here.
 *
 * Additive DTO: producers that predate omit it, and old Rust ignores the
 * unknown key. `payload` stays the authoritative verbatim copy of `event.data`.
 */
export interface DisplayHint {
  /** Which `/display` field owns this node's visibility. Omitted for `node:false`. */
  item?: DisplayItemId;
  /** Source/purpose label, e.g. "工作区规则 · AGENTS.md". */
  label?: string;
  /** Readable body/summary. Rust falls back to readable payload text. */
  body?: string;
  /** Complete original data when projection replaced/flattened it. */
  raw?: JsonValue;
  /** `false` = state update only (session title), no timeline node. */
  node?: false;
  /** Title-state value for `node:false`. */
  title?: string;
}

export interface PresentationEvent {
  seq: number;
  /** Known presentation kind or the original DSH extension event type. */
  kind: string;
  payload: JsonValue;
  /**
   * source/purpose classification (see {@link DisplayHint}). Absent on
   * old DTOs and on nodes whose existing kind semantics already carry the
   * meaning (human/assistant/thinking/tool/step/turn/compaction/approval).
   */
  display?: DisplayHint;
  surfaceOp?: SurfaceOp;
  /** DSH envelope `time` (Unix epoch ms); verbatim, absent when not on the event. */
  time?: number;
  /** DSH envelope `sourceEventSeqs` (surface events); verbatim, absent otherwise. */
  sourceEventSeqs?: number[];
  control?: boolean;
  /**
   * Process-live projection with no durable log seq (DSH 0.1.5
   * `agent/assistant-stream` frames). The Rust ingress keeps it in the delta
   * (latest-wins) tier without advancing the durable seq chain.
   */
  transient?: boolean;
  /**
   * 会话呈现地址 —— 事件所属会话的 id（与 `chat_start` /
   * `session_reset` payload 既有 `sessionId` 字段同名同值：单一事实，
   * §16.2 —— 只是呈现地址，不是 Cordis Context 或 DSH 服务对象）。发射面
   * 出口盖章（projection 折叠出口 / control 出口 / 事件构建器）；缺省 =
   * 旧发射面/降级路径，两侧都按「当前活动会话」处理（兼容窗口，不投递
   * 失败、不误丢弃）。Rust Ingress 据此分拣：携带非当前会话址的
   * durable/delta 不进当前投影。
   */
  sessionId?: string;
}

/**
 * 给展示事件盖上会话呈现地址。幂等 —— 已带址的事件原样返回
 * （`session_reset`/`chat_start` 构建器的 envelope 址与 payload.sessionId 是
 * 同一事实，不得被二次盖章改写）；无址会话（`undefined`）不盖章（兼容窗口：
 * 两侧缺省语义按当前活动会话处理）。
 */
export function withSessionAddress(
  event: PresentationEvent,
  sessionId: string | undefined,
): PresentationEvent {
  if (sessionId === undefined || event.sessionId !== undefined) return event;
  return { ...event, sessionId };
}

/**
 * Surface operation on a surface presentation event, mirroring the DSH
 * `SessionEvent.surfaceOp` envelope field. `'append'` is the ordinary path;
 * `{ op: 'replace', startSeq, endSeq }` marks a compaction rewrite.
 */
export type SurfaceOp = { op: 'replace'; startSeq: number; endSeq: number } | 'append';

/**
 * Non-durable sentinel for the JS→Rust resync-requested control event.
 * The Rust DTO exposes `seq` as u32 (napi-supported), so the sentinel must be
 * representable in u32; `u32::MAX` can never collide with a realistic DSH
 * session-log seq and is ignored by the Rust control tier before seq tracking.
 */
export const RESYNC_CONTROL_SEQ = 0xffffffff;

/**
 * （冻结形状）：一次「事件真正送到呈现层」的投递回执 ——
 * 交付路径唯一可判定的成功事实。判据（两态）：
 * - `delivered`：实际调用了 native `pushEvents` 且正常返回（首屏 `startTui`
 *   的同源边界 = native 接受调用）；
 * - `skipped`：native 缺失或未 ready —— 未投递，已读水位不得推进。
 * `pushEvents` 抛错**不产生** receipt（原样 throw，batcher 保留该批重投 ——
 * 不得包装成 delivered）。receipt 的 `sessionId` 与展示事件 envelope 的
 * `sessionId`同一呈现地址命名空间：都是会话 id 字符串，
 * 前者是投递回执归属，后者是事件寻址。
 */
export type SurfaceDeliveryReceipt =
  | { status: 'skipped'; sessionId: string; generation: number; mode: 'live' | 'replay' }
  | {
      status: 'delivered';
      sessionId: string;
      generation: number;
      mode: 'live' | 'replay';
      /**
       * 该**实际送出 DTO 批**覆盖的合格 durable 活动 seq 最大值（仅记
       * `isEligibleActivityEvent` 命中的 seq；坏 seq 不计）。无合格活动时
       * 省略 —— 0 是合法 seq 值，不得当缺失。
       */
      maxActivitySeq?: number;
    };

/** 未读判据的最小事件读面（SessionEvent 的结构化超集；不引入宿主类型依赖）。 */
export interface ActivityEventLike {
  seq?: unknown;
  type?: unknown;
  data?: unknown;
}

/**
 * 未读「用户可见」判据（活动定义，逐字落口径）：
 * `assistant/message`、`tool/result`，或 **`source.kind === 'user'`** 的
 * `user/message`（人的提示）。排除：非展示事件（边界标记/尝试/错误）、
 * `system/message`、plugin 注入的 `user/message` 载体（source.kind ≠ 'user'，
 * 含 `user-question-reply`）。source 整体缺省的旧日志按普通用户消息保守纳入
 * （与 foldTurnCopyText 的 口径一致）。
 */
export function isEligibleActivityEvent(event: ActivityEventLike): boolean {
  if (event.type !== 'assistant/message' && event.type !== 'tool/result' && event.type !== 'user/message') {
    return false;
  }
  if (event.type === 'user/message') {
    const source = (event.data as { source?: { kind?: unknown } } | null)?.source;
    const kind = (source as { kind?: unknown } | null)?.kind;
    if (kind !== undefined && kind !== 'user') return false;
  }
  return true;
}

/**
 * 合格活动事件的最大 seq（`activitySeq`）。只认非负安全整数的 seq（坏 seq
 * 不计）；没有合格活动 → `undefined`（调用方以 -1 表示「完整读卷且
 * 无合格活动」的 baseline 哨兵，两套坐标不得混用）。
 */
export function maxActivitySeqOf(events: readonly ActivityEventLike[]): number | undefined {
  let max: number | undefined;
  for (const event of events) {
    if (!isEligibleActivityEvent(event)) continue;
    const seq = event.seq;
    if (typeof seq !== 'number' || !Number.isSafeInteger(seq) || seq < 0) continue;
    if (max === undefined || seq > max) max = seq;
  }
  return max;
}

/** History replay and preview address. */
export interface DisplayWindow {
  sessionId: string;
  generation: number;
}

export interface EntryAddress {
  readonly sessionId: string;
  readonly instance: string;
}

/** History uses DisplayWindow. Actions and control batches also name the live handle. */
export type BoundWindow = DisplayWindow & EntryAddress;
export type View = BoundWindow & { pane: 'main' | 'side' | 'member' };

export type RequestBinding = EntryAddress & {
  kind: 'approval' | 'question' | 'plan-review';
  requestId: string;
  revision: number;
  callId?: string;
};

export type ModelPickerScope = 'session' | 'profile';

export type ConfigSurface = 'settings' | 'display' | 'status';

export type ConfigSaveField = {
  desired: string | boolean;
  base: JsonValue;
};

export type ConfigSaveScope = {
  fields: Record<string, ConfigSaveField>;
  /** Oldest outstanding preview in the originating window at the time of this edit. */
  pendingFrom?: number;
};

export type ModelDrafts = { imageDrafts?: string[]; imageOnly?: boolean };
export type ExitDrafts = { draftSessions?: string[]; draftRevision?: number; draftSignature?: string };

export type TuiAction = PaneAction & {
  origin?: View;
  /** Only a submission has attempts. Queue row ids name existing messages. */
  attempt?: number;
  sideWindow?: { parent: string; generation: number; child?: string; opening?: string };
};

export type MessageQuote = {
  type: 'message-quote'; text: string; sessionId: string; fromSeq: number;
  requestId: string; view: string; generation: number; childSessionId?: string;
  values: { startByte: number; endByte: number };
};

type PaneAction =
  | {
      type: 'workspace';
      scope: 'read' | 'stage' | 'preview' | 'save' | 'create' | 'close';
      snapshotId: number;
      revision: number;
      rowId: string;
      values: { scopeRevision: number; paths?: string[]; previewRevision?: number };
    }
  | {
      type: 'resume-workspace';
      scope: 'describe' | 'open';
      snapshotId: number;
      revision: number;
      sessionId: string;
      requestId: string;
      values: { scopeRevision: number };
    }
  | { type: 'mcp'; scope: 'open' | 'close' | 'probe' | 'restart'; text?: string; revision?: number }
  /**
   * Composer submit: `images` is present only when the draft carried
   * clipboard image chips. The text keeps the `[Image #N]` placeholder tokens
   * (inline anchors); the encoded bytes (canonical base64 + declared media
   * type) travel separately so the host can admit them through the official
   * DSH `admitEncodedImages` seam and assemble `{type:'image'}` content
   * blocks next to the text block.
   */
  | {
      type: 'submit';
      text: string;
      images?: SubmitImagePayload[];
      files?: SelectedFile[];
      sessionId?: string;
      /**
       * Submission identity assigned by the Rust composer. Text replies use
       * `submission-receipt`; images retain their image handshake events.
       */
      submissionId?: string;
      /** action-specific delivery scope. Missing preserves queue default. */
      scope?: 'queue' | 'steer' | 'text-only';
    }
  | { type: 'submission-model'; submissionId: string; attempt: number; requestId: string }
  | { type: 'submission-check' | 'submission-cancel'; submissionId: string; attempt: number }
  | ({ type: 'agent-preset-open' } & DisplayWindow & (
    { scope?: never } | { scope: 'default'; requestId: string; revision: number }
  ))
  | ({ type: 'agent-preset-apply'; preset: string } & DisplayWindow & (
    { scope: 'session' | 'session-and-default' } | { scope: 'default'; requestId: string }
  ))
  | { type: 'cancel'; sessionId?: string }
  | { type: 'quit'; reason?: 'hangup'; values?: ExitDrafts }
  | { type: 'fatal'; text: string; values?: { stage: string; kind: string } }
  | ({ type: 'resync'; fromSeq: number } & DisplayWindow)
  | { type: 'resize'; cols: number; rows: number }
  /** Startup picker selection: retired seam — `pick` no longer creates
   * or resumes a session (see the handler); the variant stays for the
   * merge-extensible Rust action space. */
  | { type: 'pick'; sessionId?: string }
  /**
   * Enter resumes an existing id. The plugin rechecks the switch guard
   * and rolls back to the source session if the switch fails. A missing
   * id is invalid. Only /new and /clear request a fresh session here.
   */
  | {
      type: 'resume-apply';
      sessionId?: string;
      /** open-life tokens: the producing modal's snapshot/revision. */
      snapshotId?: number;
      revision?: number;
    }
  /**
   * Ctrl+X twice confirms archive. The plugin rechecks the list revision
   * and requires a non-blank host verdict for the selected id. The registry
   * archives and drops any pin in one durable write.
   */
  | {
      type: 'resume-archive';
      sessionId?: string;
      snapshotId?: number;
      revision?: number;
    }
  /**
   * Ctrl+R in the archive view restores the selected id, including legacy
   * archived drafts. The registry does not restore the former pin.
   */
  | {
      type: 'resume-unarchive';
      sessionId?: string;
      snapshotId?: number;
      revision?: number;
    }
  /**
   * `/resume` explicit pin (archive-reversibility change): pin one non-archived
   * session through the official `ctx.workspaceRegistry.pinSession`.
   * `sessionId` is required. The host prepends the id to the registry-global
   * pin set; the picker re-pushes with fresh `pinnedSessionIds`. Refusals
   * (`WorkspaceArchivedSessionPinError`, unknown session) surface in-panel.
   * The picker no longer produces this action (`Ctrl+T` sends
   * `resume-toggle-pin`); the explicit set form stays for internal/API callers.
   */
  | {
      type: 'resume-pin';
      sessionId?: string;
      snapshotId?: number;
      revision?: number;
    }
  /**
   * `/resume` explicit unpin. Ctrl+T sends it for a draft with an existing pin.
   * The host rechecks membership before calling `unpinSession`.
   */
  | {
      type: 'resume-unpin';
      sessionId?: string;
      snapshotId?: number;
      revision?: number;
    }
  /**
   * `/resume` 置顶切换（产生点 / 处理端）：Ctrl+T 对光标行发出。
   * Rust 只回传「切换这个 id」——**目标态（pin 还是 unpin）由 TS 现读宿主
   * `pinnedSessionIds` getter 决定**，绝不使用 DTO 里的旧 `pinned` 布尔
   * TS 校验候选（非 draft、非归档、id 在当前快照且 revision 匹配）
   * 后 await 官方 `pinSession`/`unpinSession`，再读一次 getter 重推列表；
   * 失败 fail-open（就地提示、不改宿主、面板保持可用）。
   */
  | {
      type: 'resume-toggle-pin';
      sessionId?: string;
      snapshotId?: number;
      revision?: number;
    }
  /**
   * `/resume` 关闭：只终止该次打开的寿命 —— TS 释放呈现
   * snapshot、abort 在飞搜索、拒绝迟到的回推/请求；**不得**修改 session、
   * 偏好或宿主实体。Rust 仅在真正关模态时发一次（搜索行的分层 Esc 只清
   * query/离焦、不发；Enter 已由 resume-apply 结束、不双发）。同 snapshot 的
   * 合法旧 revision 也可关闭；不同 snapshot 的 close 被忽略。
   */
  | { type: 'resume-close'; snapshotId?: number; revision?: number }
  /**
   * `/resume` 按需全量加载：Rust 只在面板首次落在「全部/已归档」
   * 且剩余行仍在加载（`remainingState: "loading"`）时发一次；TS 据此启动
   * 延后的全语料加载（每个打开寿命至多一次，重复请求无效果）。`snapshotId`
   * 为打开寿命 token，`revision` 为发出请求时的载荷 revision（原样回传）。
   */
  | { type: 'resume-load-all'; snapshotId?: number; revision?: number }
  /**
   * `/resume` cursor-hover pre-warm（Unit 5A）：the picker's cursor settled on
   * one row for its dwell window, or left the list (`sessionId` absent). The
   * host opens the log READ-ONLY: no write lease, no UI change, failures
   * silent. A hover on the row Enter then confirms makes the host's own
   * `coldLogMemo` serve the decoded log, skipping the cold read+validate.
   */
  | { type: 'resume-hover'; sessionId?: string }
  | {
      type: 'resume-search';
      query: string;
      revision: number;
      snapshotId: number;
      searchScope: {
        queryRevision: number;
        scopeRevision: number;
        sourceFrameRevision: number;
        includeSessionIds: string[];
        waitingForScope: boolean;
        scopeIncomplete?: boolean;
        followUp?: 'more' | 'retry';
        resultFrameRevision?: number;
      };
    }
  /**
   * `/login`（contract）：listing 的 Enter。`revision` 必须等于 Rust
   * 当前帧的 revision，不匹配的动作整帧丢弃、不结算当前尝试；`rowId` 原样
   * 回带所选行的稳定身份（TS 侧按行 identity 路由，Rust 不解释）。
   */
  | { type: 'login-select'; revision: number; rowId: string }
  /**
   * `/login`（contract）：prompting 的 Enter —— **唯一**允许携带
   * 明文的通道；`value` 在 TS 侧用完即弃，绝不进日志/控制事件快照/
   * `command_result`（select 相回传选中的 option.id，不是 label）。
   * revision 规则同 `login-select`。
   */
  | { type: 'login-answer'; revision: number; value: string }
  /**
   * `/login`（contract）：Esc / Ctrl+C 的取消 —— `waiting_browser`
   * 下每键恰好触发一次、不退出进程；过期 revision 整帧丢弃。
   */
  | { type: 'login-cancel'; revision: number }
  /**
   * `/login`（contract）：listing 的 Esc —— 关闭浮层，零状态变化。
   */
  | { type: 'login-close'; revision: number }
  /** approvalKey echoes a real callId only. The nonce identifies the callback. */
  | { type: 'approve'; approvalKey?: string; requestId: string; revision: number }
  | { type: 'deny'; approvalKey?: string; requestId: string; revision: number }
  /** Ask-User-Question answer: one answer item per question. */
  | {
      type: 'question-answer';
      requestId: string;
      approvalKey?: string;
      revision: number;
      answers: Array<{ id: string; selected: string[]; custom?: string }>;
    }
  | { type: 'plan-review-decision'; requestId: string; sessionId: string; generation: number; revision: number;
      value: 'approve' | 'continue' | 'close'; text?: string; approvalKey?: string }
  /**
   * Slash-command execution: the typed line starting with `/`.
   * The JS bridge resolves it against the `ctx.commands` registry — resolved
   * commands never reach the model.
   */
  | {
      type: 'command-submit';
      scope?: 'text-only';
      values?: ExitDrafts & ModelDrafts;
      line: string;
      images?: SubmitImagePayload[];
      files?: SelectedFile[];
      sessionId?: string;
      submissionId?: string;
    }
  /**
   * `/permission` 危险确认的第二 Enter：动作携带
   * **武装 token**（`preset` = 武装的预设值 + `revision` = 确认面构建时的
   * catalog 代际 + `armedCurrent` = 武装时刻的环可见 current）送 TS 复验，
   * 而非直接提交官方命令 —— Rust 的本地代际快筛只对照最后投递的 DTO，
   * control 未被 Rust 消费的窗口里旧值可过门。TS 在提交官方
   * `/permission <preset>` 前现读 `catalog()`/`current(session)`：代际不符、
   * 现读值 ≠ `armedCurrent`（事件外漂移，XF-C）、值已不在
   * catalog、或危险等级不再是 `danger-full-access` → 拒绝（错误卡 + 重推
   * 列表），不符即官方命令不落地。typed `/permission` 不经此门
   * （带参直走官方 handler）。
   */
  | {
      type: 'permission-confirm';
      preset: string;
      revision: number;
      armedCurrent: string | null;
    }
  | {
      type: 'config-save';
      sessionId: string;
      generation: number;
      requestId: string;
      scope: ConfigSurface;
      values: Partial<Record<ScopeId, ConfigSaveScope>>;
    }
  /**
   * `/status` picker confirmation (Phase 2): the user confirmed the full
   * item selection at `scope`. The host saves it, recomputes the effective
   * status line, re-emits `status_config` and pushes a Chinese
   * `command_result`.
   */
  | { type: 'account-balance-refresh' }
  | { type: 'timeline-toggle'; sessionId: string; generation: number; requestId: string; values: { showTimeline: boolean } }
  /**
   * Timeline `f` selects a successful turn's inclusive `turn/end` sequence.
   * With no boundary, use the latest `turn/end` regardless of reason, as
   * `/fork` does. The host creates a child with `readonlyView().fork(childId, { at })`.
   * （外部）：`sessionId` + `generation` 是 Rust 构造点
   * 盖上的 surface identity（模型当前持有的 session id 与从 session_reset /
   * 快照学到的 generation）。TS admission（admitForkBoundary →
   * admitBranchIdentity）按合同对 exact active session / 当前 generation
   * 做 fail-closed 重验证；缺章仅容忍于「从未发过 session_reset 且 generation
   * 仍为 0」的直启窗口。
   */
  | {
      type: 'fork-apply';
      /** Explicit timeline cut. Slash commands and rewind have their own selection rules. */
      scope?: 'timeline';
      boundary?: number;
      sessionId?: string;
      generation?: number;
      /** Durable Session Log seq represented by the Rust projection. */
      projectionRevision?: number;
    }
  /**
   * Request the rewind picker via `/rewind`, `/undo`, or idle Esc Esc.
   * The host sends the `rewind_picker` control event with the turns
   * that have a valid `turn/end` in the Session Log.
   */
   | { type: 'rewind-open' }
  /**
   * Confirm the selected turn's inclusive `turn/end` sequence. The turn
   * may have succeeded, been aborted, or ended in an error.
   * The host uses the same transition as `pply` to create and enter
   * the child. The original session and its history remain available.
   *
   * 同 `pply` —— Rust 构造点盖 session id + generation 章，TS
   * admission fail-closed 重验证。
   */
   | {
      type: 'rewind-apply';
      boundary: number;
      sessionId?: string;
      generation?: number;
      /** Durable Session Log seq represented by the rewind picker. */
      projectionRevision?: number;
    }
  | { type: 'model-close'; snapshotId: number }
  | { type: 'auxiliary-close' | 'auxiliary-refresh'; snapshotId: number }
  | { type: 'auxiliary-preview'; snapshotId: number; revision: number; requestId: string; rowId: string; values: AuxiliaryDraft }
  | { type: 'auxiliary-apply'; snapshotId: number; revision: number; requestId: string }
  /** Resolve a catalog row. The response echoes the request and catalog revision. */
  | { type: 'model-pick-model'; snapshotId: number; requestId: string; provider: string; model: string; revision: number; scope?: ModelPickerScope }
  /**
   * `/model` picker — final apply: the user confirmed the exact route
   * (provider + model + optional reasoning effort) at the picker's `revision`.
   * Only explicit profile scope requests a default write. The request stays open
   * until an apply, error, image conflict or refreshed snapshot arrives.
   */
  | { type: 'model-apply'; snapshotId: number; requestId: string; values?: ModelDrafts; provider: string; model: string; reasoningEffort?: string; revision: number; scope?: ModelPickerScope }
  /** Open the session's user terminal and optionally write the command. */
  | { type: 'shell-execute'; submissionId: string; command: string; sessionId?: string; cols?: number; rows?: number }
  | { type: 'side-decide'; sessionId: string; generation: number; requestId: string; scope: 'apply' | 'cancel' | 'confirmed' }
  | { type: 'side-open'; sessionId: string; generation: number }
  | { type: 'user-terminal-input'; sessionId: string; terminalId: string; attachmentId: string; data: string }
  | { type: 'user-terminal-resize'; sessionId: string; terminalId: string; attachmentId: string; cols: number; rows: number }
  | { type: 'user-terminal-detach'; sessionId: string; terminalId: string; attachmentId: string }
  | ({ type: 'team-mode'; scope: 'enable' | 'disable' | 'retry-default' | 'confirm-default'; revision: number } & DisplayWindow)
  | ({ type: 'member-submit'; childSessionId: string; submissionId: string; text: string; images?: SubmitImagePayload[]; scope?: 'queue' | 'steer' } & DisplayWindow)
  | ({ type: 'member-cancel'; childSessionId: string } & DisplayWindow)
  | ({ type: 'member-rename'; childSessionId: string; submissionId: string; text: string } & DisplayWindow)
  | ({ type: 'job-kill'; jobId: string } & DisplayWindow)
  | ({ type: 'job-follow'; requestId: string; jobId?: string } & DisplayWindow)
  | ({ type: 'subagent-interrupt'; childSessionId: string } & DisplayWindow)
  | ({ type: 'subagent-transcript-open'; childSessionId: string } & Partial<DisplayWindow>)
  | { type: 'subagent-transcript-close'; childSessionId: string }
  | { type: 'queue-cancel'; submissionId: string }
  | { type: 'queue-steer'; submissionId: string }
  /**
   * 队列行级 `[edit]` — 请求解析该条全文（staged 提交
   * 或持久 Inbox 条目）并回推 `queue_edit_load` 控制事件供 Rust 回装
   * composer（Grok EditSelected 同语义）。
   */
  | { type: 'queue-edit'; submissionId: string }
  | { type: 'queue-view'; submissionId: string }
  /**
   * queue live edit: write the composer's current text back to the
   * same queue row IN PLACE (staged lane draft / Inbox `next-turn` via
   * `Inbox.replace` with the same id). Sent on every composer change while
   * editing; it never creates a second queue and never reorders the row.
   * Empty text is ignored (the row keeps its last non-empty content).
   * `scope: 'final'` marks the write emitted when the user finished editing:
   * the host reports `unchanged` when the row already holds the text (no
   * success toast), `updated` after a real replace/lane edit, and answers
   * every result through `queue_edit_sync_result` with `revision` (the Rust
   * write sequence) so stale results can be dropped.
   */
  | {
      type: 'queue-edit-sync';
      submissionId: string;
      text: string;
      scope?: 'final' | 'final-changed';
      /** Rust edit write sequence; echoed in `queue_edit_sync_result.seq`. */
      revision?: number;
    }
  /**
   * 队列行级 `[Send now]` — 官方 seam 组合立即派发该条
   * （运行中：remove + steer；空闲：remove + followup）。
   */
  | { type: 'queue-send-now'; submissionId: string }
  /** Ask the stamped Agent to wake its Inbox. The host alone claims and delivers rows. */
  | { type: 'queue-resume-unclaimed'; sessionId?: string; generation?: number }
  /** Stage 4：clear only unclaimed rows (staged drafts + Inbox next-turn). */
  | { type: 'queue-clear-unclaimed'; sessionId?: string; generation?: number }
  | { type: 'diff-picker'; scope: 'refresh' | 'close' | 'cancel'; requestId?: string; revision?: number; values?: { staged?: boolean } }
  | { type: 'diff-picker'; scope: 'preview'; requestId: string; text: string; values?: { staged?: boolean } }
  | { type: 'orca-file'; scope: 'open' | 'diff'; text: string; values: { staged?: boolean; focus: true } }
  | { type: 'change-preview'; requestId: string; scope: 'open' | 'cancel'; values: { token: string; seq: number; turn: number; index: number } | { path: string; turn: number | null } }
  | { type: 'file-reference-query'; text: string; revision: number; sessionId?: string; scope?: 'path' | 'diff-path' }
  | { type: 'selection-copy'; requestId: string; view: string; text: string }
  | { type: 'terminal-copy-result'; requestId: string; status: 'sent' }
  | { type: 'terminal-copy-result'; requestId: string; status: 'failed'; reason: string }
  | MessageQuote
  | {
      type: 'copy';
      text: string;
      /** display label echoed back in `copy_result` so the
       * hint can say WHAT was copied (turn 3 / block metadata / visible range). */
      scope?: string;
      requestId?: string;
    };

/**
 * `/resume` 行详情里的 Git 归属判别位（载荷 `gitStatus`）：正常在分支上 /
 * 不在任何 Git 仓库 / detached HEAD / 无法判定。每个会话都给定一个值。
 */
export type ResumeGitStatus = 'ok' | 'not-git' | 'detached' | 'unknown';

/** One startup-picker entry: a persisted/live session the user may resume. */
export interface PickerSession {
  /** The DSH session id (resume key). */
  sessionId: string;
  /** Absolute cwd the session was created in (display hint), when known. */
  cwd?: string;
  /** Unix epoch ms creation time (display hint, newest first). */
  createdAt?: number;
  /** Latest durable session/title text, when available. */
  title?: string;
  /** Host blank flag for display. An absent verdict stays visible and is never auto-claimed. */
  draft?: boolean;
  /**
   * In the registry-global DSH archive set (`ctx.workspaceRegistry`). Archived
   * rows are still delivered to the TUI (which hides them by default) so the
   * user can reveal them with the filter; they are excluded from startup claim
   * candidates and from the archive action.
   */
  archived?: boolean;
  /**
   * In the registry-global DSH pin set (`ctx.workspaceRegistry.pinnedSessionIds`).
   * Fail-open like `archived`: an unavailable pin surface marks nothing. The
   * `/resume` payload assembly floats pinned rows ahead (the one sorting point;
   * Rust renders the payload order verbatim) and the TUI badges them. Pinning
   * and archival are mutually exclusive on the host, so a row is never both.
   */
  pinned?: boolean;
  /**
   * `max(event.time)` over the log (Unix epoch ms) — the LRU/claim key. Falls
   * back to `createdAt` at the comparison sites (`claimRecency`); the official
   * persistence snapshot carries no update time. NOT "message activity" and
   * never used for the picker's display order (see `lastActivityTime`).
   */
  lastEventTime?: number;
  /**
   * `/resume` 面板重设计：**最近消息活动时间** —— 本会话**自有尾部**
   * （`seq >= inheritedEventCount`，fork 继承前缀不算）里 `seq` 最大的
   * `isEligibleActivityEvent` 事件的 `time`（`assistant/message`、`tool/result`、
   * 真人 `user/message`；与未读徽标同一谓词）。标题、`command/run|done`、
   * `permission/preset`、`assistant/attempt`、`tool/call`、`system/message`、
   * inbox splice 都不是活动。行的可见时间列与整张列表的排序键（子树内取 max）
   * 都由它派生；无活动时省略 —— 排序/显示回退 `createdAt`，绝不拿全事件
   * `lastEventTime` 或 `lastOpenedAt` 冒充。
   */
  lastActivityTime?: number;
  /**
   * `/resume` 位置滤镜（当前项目）：行 `cwd` 与当前会话 `cwd` 属于同一项目。
   * Git 项目 = 同一个 **common dir**（同一 clone 的所有 worktree 同属一个项目；
   * 不按 remote 合并不同 clone）；非 Git 项目 = 当前目录本身。`undefined` =
   * 无法判定（无 cwd / 路径已删除 / 探测失败），只进「全部」；只有确证不属于
   * 时才 `false`。
   */
  inCurrentProject?: boolean;
  /**
   * `/resume` 位置滤镜（当前工作树）：行 cwd 落在**同一个 worktree 根**（该根
   * 自身及其子目录）。判据 = 行自己的 worktree 根等于当前会话的 worktree 根，
   * 所以同 clone 的兄弟 worktree 不匹配。非 Git 没有工作树概念（该档不可用，
   * 见顶层 `worktreeScopeAvailable`）；`undefined` = 无法判定。
   */
  inCurrentWorktree?: boolean;
  /**
   * 会话详情：该行自己的 canonical Git worktree 根（不是当前会话的）。仅 Git
   * 仓库行；非 Git / 已删除路径 / 未知时省略。
   */
  worktreePath?: string;
  /** 会话详情：该行自己的当前分支名；detached HEAD、非 Git、读不到时省略。 */
  gitBranch?: string;
  /**
   * 会话详情：该行 cwd 自己的 Git 归属判别位 —— `ok`（正常在分支上）/
   * `not-git`（不在任何 Git 仓库）/ `detached`（HEAD 不在分支上，故
   * `gitBranch` 省略）/ `unknown`（已删除、git 不可用、超时或读不到）。
   * 每个会话都给一个值；未知就用 `unknown`，绝不冒充成正常或非 Git。
   */
  gitStatus?: ResumeGitStatus;
  /** 可选的行摘要。查询中的片段只取自当前的 resume_search_results。 */
  snippet?: string;
  /** Parent fork lineage identity, when present in the immutable header. */
  parentSession?: string;
  /**
   * the parent's folded title when the parent is itself
   * a candidate — the picker row shows 「⎇ <title>」 instead of the bare id.
   */
  parentTitle?: string;
  /**
   * （血缘树）：该行在展示森林中的逻辑深度 —— 草稿块/置顶段/树根为 0，
   * 每层 +1。载荷组装点恒填写（wire 目标为必填）；TS 载体类型保持可选，
   * 认领/比较路径与既有夹具不构造它。视觉封顶 3 层是 Rust 呈现面的事，逻辑值不截断。
   */
  depth?: number;
  /**
   * 呈现森林中该行的**直接子行**数（非全部后代）；平推行（草稿/置顶）恒 0。
   */
  childCount?: number;
  /**
   * 过滤/提升后的**呈现父行** id —— 只保证当前页无悬空缩进
   * （孤儿降根/置顶段/草稿块/树根省略）。绝不回写 parentSession 的原谱系。
   */
  treeParentId?: string;
  /**
   * 该会话最近一次 committed 打开的 epoch ms（用户层 sessionList 偏好，
   * readSessionList 读出）；未知省略，绝不拿 lastEventTime/createdAt 冒充。
   */
  lastOpenedAt?: number;
  /**
   * 该行子树（含自身）的 max(lastOpenedAt) —— 打开快照的初始光标
   * 选取键；平推行 = 自身值；整棵子树从未打开则省略。**不是排序键**（面板
   * 重设计后只有消息活动时间排序）。
   */
  subtreeLastOpenedAt?: number;
  /**
   * （未读徽标 `●`）：该会话有未看的新活动 —— `activitySeq >
   * lastSeenSeq`（activitySeq = 用户可见事件白名单的最后一条 seq）。
   * 归档行恒省略（归档行不参与未读）；游标缺失/日志未读到时也省略
   * （缺游标初次视为已读，fail-open）。
   */
  unread?: boolean;
  /**
   * 沿原谱系（parentSession）聚合到该祖先行上的**未读后代会话**数
   * （不含自己，不是事件数；折叠子会话的新活动必须一眼可见 —— 硬要求）。
   * 只落在候选集内可见的非归档祖先行上；0 省略。> 0 时 Rust 渲染 `●n`。
   */
  unreadDescendantCount?: number;
  /**
   * （运行徽标 `▶`）：宿主 `workspace/session-activity` 家族
   * （turn/job/subagent/schedule）合并结果对该会话**非空**。
   * 只在确证非空时下发 `true`：查询 seam 缺失/抛错一律省略（fail-open），
   * 绝不伪造 `false` 冒充已计算。
   */
  running?: boolean;
  /**
   * **形状预留，不计算**（单一合同：字段名与载荷位置从
   * 第一天就在 DTO，忙时切换〔分批第 5 批〕才计算填充）。宿主 activity 结果
   * 不携带待确认事实，精确判据未定 —— 恒省略，渲染侧自然缺失。
   */
  waiting?: boolean;
}

/**
 * Per-row status of a login/logout listing. Two axes, because the two kinds of
 * evidence are not the same fact (wording):
 * - account rows: `signed-in` / `signed-out` — the host account view
 *   (`credential-stored` / `signed-out`);
 * - key rows (flow records and credential references): `configured` /
 *   `configured-not-enabled` (record present, provider profile missing) /
 *   `not-configured` — a stored credential never claims remote validity.
 * `unknown` is an explicit third fact and is emitted whenever the state could
 * not be read: a failed or absent seam is never reported as signed out / not
 * configured.
 */
export type LoginRowStatus =
  | 'signed-in'
  | 'signed-out'
  | 'configured'
  | 'configured-not-enabled'
  | 'not-configured'
  | 'unknown';

/**
 * One row of the `login_attempt` listing (contract `list.rows`).
 * `id` is the stable row identity — `{provider, source, refOrKey, method?}`
 * injectively encoded (see `src/login.ts`); Rust echoes it verbatim in
 * `login-select` and never interprets it. `label` is the primary line
 * (provider name), `detail` the secondary line (method/source); `status` is
 * the row's observed state (see {@link LoginRowStatus}); it is present on
 * every row the listing can address, `unknown` included.
 */
export interface LoginAttemptRow {
  id: string;
  label: string;
  detail?: string;
  kind: 'flow' | 'reference' | 'account';
  status?: LoginRowStatus;
}

/**
 * `login_attempt` payload (contract). One phase section per frame:
 * `phase !== 'listing'` → `list` absent; `phase !== 'prompting'` → `prompt`
 * absent; and so on. Rust drops frames whose `revision` is older than the
 * current one (full-snapshot semantics, no incremental merge).
 */
export interface LoginAttemptPayload {
  /** Monotonic per session; Rust discards frames below its current revision. */
  revision: number;
  phase: 'listing' | 'prompting' | 'waiting_browser' | 'completing' | 'closed';
  /** Overlay title, final wording (TS resolves i18n before pushing). */
  title?: string;
  list?: {
    /** Optional footer semantics; absent means login for older producers. */
    action?: 'login' | 'logout';
    rows: LoginAttemptRow[];
    /** Current filter word (initial value for Rust-local filtering). */
    filter: string;
    /**
     * Optional command-scoped initial visibility set (row ids). Present only
     * when the host opened the list for a name it matched exactly (e.g.
     * `/login <provider>` with several methods): Rust shows exactly these rows
     * until the user edits or clears the search, then falls back to the normal
     * full-list substring search. Absent = plain full list (old producers).
     */
    focusIds?: string[];
    /** Neutral hint when the list has zero rows. */
    emptyHint?: string;
  };
  prompt?: {
    kind: 'text' | 'secret' | 'select';
    message: string;
    placeholder?: string;
    options?: Array<{ id: string; label: string; description?: string }>;
  };
  browser?: { message: string; url?: string; code?: string; expiresAt?: number };
  completing?: { message: string; canCancel?: boolean };
  settled?: {
    outcome: 'authorized' | 'cancelled' | 'failed';
    /** States only verifiable facts — never "you are logged in". */
    message: string;
    tone: 'success' | 'neutral' | 'error';
  };
}

/** In-process adapter. The native boundary adds one control header per batch. */
export interface NativeBinding {
  startTui(options: {
    initialEvents: PresentationEvent[];
    onAction: (action: TuiAction) => void;
    /**
     * Retired from TS usage (startup goes straight to a fresh
     * composer; the picker lives on as /resume's data plane via the
     * `resume_picker` control event). The field stays because the Rust
     * binding contract keeps `PickerOptions` — startTui remains callable with
     * it (e.g. debug boots), and `pick` actions stay accepted.
     */
    picker?: { sessions: PickerSession[]; prompt?: string };
  }): void;
  pushEvents(events: PresentationEvent[]): void;
  /**
   * Open a dedicated `(sessionId, generation)` history batch. History frames
   * pushed through `pushHistoryChunk` bypass the live 4,096 durable ring, so a
   * long log replay can never overflow it (overflow requests a full resync and
   * re-replays the log). The explicit `sealHistoryBatch` is the only call that
   * hands the frames to the TUI thread and advances the durable watermark.
   * `deltaFrom` names the proven warm prefix: the TUI restores it and folds only
   * `seq > deltaFrom`. Omit it for a full replay.
   */
  beginHistoryBatch?: (
    window: { sessionId: string; generation: number },
    endSeq: number,
    deltaFrom?: number,
    prefixDigest?: string,
    projectionVersion?: number,
    targetDigest?: string,
  ) => HistoryBatchOutcome;
  pushHistoryChunk?: (window: { sessionId: string; generation: number }, events: PresentationEvent[]) => HistoryBatchOutcome;
  sealHistoryBatch?: (window: { sessionId: string; generation: number }) => HistoryBatchOutcome;
  cancelHistoryBatch?: () => boolean;
  /**
   * Read-only warm switch-back probe: the cached prefix this process already
   * folded for `sessionId`, or null/undefined when it holds none. The hit names
   * the boundary event (`anchorSeq`/`anchorKind`/`anchorTime`) so the host can
   * prove this exact replay still contains it; only then may it send ONLY
   * `seq > appliedSeq` through the history batch.
   */
  historyPrefix?: (
    window: { sessionId: string; generation: number },
    latestSeq: number,
  ) => HistoryPrefixHit | null;
  /** Drop a cached prefix whose boundary no longer matches the replay. */
  invalidateHistoryPrefix?: (window: { sessionId: string; generation: number }) => boolean;
  dispose(): void;
  /** Diagnostic hook (NOT part of the binding contract — the loader only
   * requires the three core functions; present in this build). */
  debugStats?: () => DebugStats;
}

/**
 * A warm switch-back probe hit (mirrors the Rust `HistoryPrefixHit` napi
 * object). The cache is keyed by session id; the boundary fields prove that the
 * host's replay still contains the exact event the fold ended on.
 */
export interface HistoryPrefixHit {
  /** Highest durable seq this process already folded. */
  appliedSeq: number;
  /** Seq of the boundary event (equals `appliedSeq`). */
  anchorSeq: number;
  /** Kind of the boundary event. */
  anchorKind: string;
  /** Envelope time of the boundary event (epoch ms), when present. */
  anchorTime?: number;
  /** Digest of the full delivered prefix, or empty for an unproven entry. */
  digest: string;
  /** Projection version the digest was computed with. */
  projectionVersion: number;
}

/**
 * Typed outcome of one history-batch call (mirrors the Rust
 * `HistoryBatchOutcomeJs` napi string enum). Never a loose string: every caller
 * must handle `superseded` / `needs-replay` explicitly.
 */
export type HistoryBatchOutcome =
  | 'begun'
  | 'chunk-accepted'
  | 'stale'
  | 'foreign-frame'
  | 'no-batch'
  | 'sealed'
  | 'superseded'
  | 'needs-replay'
  | 'cancelled';

/**
 * Cohesive history-batch capability. Checked once via
 * {@link historyBatchTransport}; a partial native never exposes half of it.
 */
export interface HistoryBatchTransport {
  begin(
    window: { sessionId: string; generation: number },
    endSeq: number,
    deltaFrom: number | undefined,
    prefixDigest: string,
    projectionVersion: number,
    targetDigest: string,
  ): HistoryBatchOutcome;
  pushChunk(window: { sessionId: string; generation: number }, events: PresentationEvent[]): HistoryBatchOutcome;
  seal(window: { sessionId: string; generation: number }): HistoryBatchOutcome;
  cancel(): boolean;
  prefix(window: { sessionId: string; generation: number }, latestSeq: number): HistoryPrefixHit | null;
  invalidate(window: { sessionId: string; generation: number }): void;
}

/**
 * The cohesive history transport, or null when the loaded native predates it.
 * Capability presence is decided here once; callers never re-check individual
 * optional methods.
 */
export function historyBatchTransport(native: NativeBinding): HistoryBatchTransport | null {
  const {
    beginHistoryBatch,
    pushHistoryChunk,
    sealHistoryBatch,
    cancelHistoryBatch,
    historyPrefix,
    invalidateHistoryPrefix,
  } = native;
  if (
    typeof beginHistoryBatch !== 'function'
    || typeof pushHistoryChunk !== 'function'
    || typeof sealHistoryBatch !== 'function'
    || typeof cancelHistoryBatch !== 'function'
    || typeof historyPrefix !== 'function'
    || typeof invalidateHistoryPrefix !== 'function'
  ) {
    return null;
  }
  return {
    begin: (window, endSeq, deltaFrom, prefixDigest, projectionVersion, targetDigest) =>
      beginHistoryBatch(window, endSeq, deltaFrom, prefixDigest, projectionVersion, targetDigest),
    pushChunk: (window, events) => pushHistoryChunk(window, events),
    seal: (window) => sealHistoryBatch(window),
    cancel: () => cancelHistoryBatch(),
    prefix: (window, latestSeq) => historyPrefix(window, latestSeq),
    invalidate: (window) => { invalidateHistoryPrefix(window); },
  };
}

/**
 * Diagnostic snapshot of the bridge (mirrors the Rust `DebugStats` napi
 * object; absent fields mean null/None on the Rust side).
 */
export interface DebugStats {
  /** Events pushed into the JS→Rust ingress across all tiers. */
  eventsSeen: number;
  durablePending: number;
  deltaPending: boolean;
  controlPending: number;
  /** Highest durable seq accepted (undefined before the first durable event). */
  lastSeq?: number;
  resyncRequested: boolean;
  droppedDurable: number;
  seqGaps: number;
  sinkPending: number;
  sinkDurablePending: number;
  sinkDeltaPending: boolean;
  sinkCoalescedDeltas: number;
  /** True while the TUI thread is running. */
  tuiAlive: boolean;
  /** Actual warm switch-back restores on the TUI thread. */
  historyHits?: number;
  /** Cached session histories currently resident. */
  historyEntries?: number;
  /** The TUI model's bound session (last applied round). */
  tuiSessionId?: string;
  /** The TUI model's bound surface generation. */
  tuiGeneration?: number;
  /** The TUI model's applied durable watermark. */
  tuiAppliedSeq?: number;
  /** Presentation nodes currently folded into the TUI model. */
  tuiNodes?: number;
  /** Stable observable content of those nodes (diagnostic comparison). */
  tuiContent?: string;
  /** Microseconds for the last warm switch-back restore + delta fold. */
  historyRestoreUs?: number;
  /** Microseconds for the last full history-batch fold. */
  historyFoldUs?: number;
}

/**
 * One clipboard image riding a `submit` action. `mediaType` is the
 * declared type verified against the decoded bytes during DSH admission;
 * `data` is the canonical base64 of the ENCODED image bytes; `name` is
 * present only for sources that carry a filename — clipboard rasters have
 * none (and a name is never interpreted as a path, per the DSH contract).
 * `displayNumber`/`tokenOrdinal` are the composer chip identity (same shape
 * as `attachments.ts`): the outgoing text carries `[Image #N]` anchors, and
 * the no-store degradation must not mistake them for prose.
 */
export interface SubmitImagePayload {
  order?: number;
  mediaType: string;
  data: string;
  name?: string;
  displayNumber?: number;
  tokenOrdinal?: number;
}

/**
 * Validated plugin config (composition `config` is the base; schemastery
 * object keys are optional by default — absent at runtime means undefined).
 *
 * DSH 0.1.7-rc.2 settings seam: the user layer lives in the active profile's
 * patch for the `dsh-build` entry and is edited through `ctx.settings.update`
 * — the standalone `SettingsScope`/`settings.register` seam is gone. The
 * fields the user may change live are declared `.volatile()` in the exported
 * `Config` schema; the Loader resolves each of them to a stable
 * `Volatile<T>` reference whose `.get()` returns the CURRENT resolved value
 * (schema defaults < composition base < user profile patch). Reads therefore
 * go through `.get()`; a volatile-only profile write hot-commits into these
 * references without remounting the plugin.
 */
export interface PluginConfig {
  /** User-layer session preferences; no pin state or authoritative session list. */
  sessionList?: Volatile<import('./config/user-settings.js').SessionListState | undefined>;
  /** Resume this persisted session id instead of creating a fresh session. */
  resumeSessionId?: string;
  /** Explicit provider route override (default: `agentDefaultModel.currentSelection()`). */
  provider?: string;
  /** Explicit model id override (default: `agentDefaultModel.currentSelection()`). */
  model?: string;
  /** Live-event batch coalesce window in ms (default 40). */
  batchDelayMs: number;
  /** Live settings: show Tool rows (default true). */
  showTool?: Volatile<boolean | undefined>;
  /** Live settings: show Thinking presence (default true). */
  showThinking?: Volatile<boolean | undefined>;
  /** Live settings: thinking collapsed by default (default true). */
  thinkingCollapsed?: Volatile<boolean | undefined>;
  /** Live settings: show Turn markers (default false). */
  showTurn?: Volatile<boolean | undefined>;
  /** Live settings: show Step markers (default false). */
  showStep?: Volatile<boolean | undefined>;
  /** Fullscreen two-column turn rail (default false, persisted). */
  showTimeline?: Volatile<boolean | undefined>;
  /** Live settings: display section (`preset` + per-item switches). */
  display?: Volatile<DisplaySectionValue | undefined>;
  /** Live settings: status-line section (per-item switches). */
  status?: Volatile<StatusSectionValue | undefined>;
  /** Live settings: interface language (`system|zh|en`). */
  language?: Volatile<LanguageSetting | undefined>;
  theme?: Volatile<ThemeSetting | undefined>;
  /** Live settings: startup screen mode (`fullscreen|minimal|remember`). */
  startupMode?: Volatile<StartupModeSetting | undefined>;
  /**
   * Live settings: startup session behaviour — `claim` (default) claims the
   * least-recently-used safe draft in this cwd, `new` forces a fresh
   * draft every start. Read before any agent exists (bootstrap); overridden by
   * the project layer (`<cwd>/.dsh-build/settings.yaml`).
   */
  sessionStartup?: Volatile<SessionStartupSetting | undefined>;
  /**
   * Live settings: background-job output notification throttle —
   * `off` disables the notifications entirely; `1s|3s|10s` coalesce dense
   * `output` pushes into one `job_output` control event per window (default
   * `1s`). Terminal settlements always flush immediately.
   */
  jobOutputThrottle?: Volatile<JobOutputThrottleSetting | undefined>;
  presentEnabled?: Volatile<boolean | undefined>;
}

/** Display section shape as stored in the plugin config (see `Config` schema). */
export interface DisplaySectionValue {
  preset?: DisplayPresetId;
  items?: Partial<Record<DisplayItemId, boolean>>;
}

/** Status section shape as stored in the plugin config (see `Config` schema). */
export interface StatusSectionValue {
  items?: Partial<Record<StatusItemId, boolean>>;
}

// ---------------------------------------------------------------------------
// manual-shell lifecycle records (versioned, JSON-safe, immutable).
//
// Manual shell persists ONLY one atomic official `user/message` carrier per
// settled execution, with the structured facts in its
// `meta['dsh-build/shell']` record. `ShellLifecycleEvent` is
// the projection DTO the plugin derives from that carrier for the Rust TUI's
// Shell-block presenter, and `meta['dsh-build/shell']` carries the same shape.
// The superseded carriers — the plugin-custom `dsh-build/shell` event, then the
// official `tool/call` + `tool/result` pair with a `shell-<uuid>`
// callId — are NOT read (no backwards compatibility,
// old data included). They are deliberately plain data: no AbortSignal, no
// private API.
// ---------------------------------------------------------------------------

export const SIDE_CLOSED_RECORD = 'plugin:dsh-build/side-closed';
export const SHELL_EXIT_RECORD = 'plugin:dsh-build/pending-shell';

/** Version of the shell lifecycle event schema (bump when the shape changes). */
export const SHELL_EVENT_VERSION = 1;

/** The single terminal states a shell execution can settle into. */
export type ShellState =
  | 'queued'
  | 'running'
  | 'success'
  | 'error'
  | 'denied'
  | 'cancelled'
  | 'dropped';

/** One manual-shell lifecycle record (versioned, immutable). */
export interface ShellLifecycleEvent {
  /** Schema version. */
  version: number;
  /** Stable execution identity (`shell-<uuid>`): internal correlation only, never a log carrier key. */
  executionId: string;
  /**
   * The Rust-origin `submissionId` from the `shell-execute` action.
   * Required on every lifecycle record. Used by the Rust presenter to
   * correlate the shell block back to the original submission.
   */
  submissionId: string;
  /** The `!`-stripped raw command text (echoed back for the block header). */
  command: string;
  /**
   * Authoritative cwd read at admission time from the exact Agent / session
   * meta. Present on the `running` row and every settled record.
   */
  cwd: string;
  /** The lifecycle state this record reports. */
  state: ShellState;
  /**
   * True on every lifecycle record of a background Bash execution. The
   * start receipt is the settled record that additionally carries `jobId`;
   * later outcomes are never durable here.
   */
  background?: true;
  /** Official `ctx.jobs` id returned by the Bash tool for a background start. */
  jobId?: string;
  /**
   * The session sequence number of the official carrier event this record was
   * derived from (the atomic `user/message` carrying `meta['dsh-build/shell']`).
   */
  seq: number;
  /**
   * Sandbox facts from the settled foreground result. Present on settled
   * events that carried a sandbox-stamped value; absent otherwise.
   */
  sandbox?: { mode: string; denied: boolean; enforcement?: string };
  /** Settled foreground stdout (bounded, JSON-safe); present on success/error. */
  stdout?: string;
  /** True when the foreground stdout was truncated by the executor (exact shape). */
  stdoutTruncated?: boolean;
  /** Settled foreground stderr (bounded, JSON-safe); present on success/error. */
  stderr?: string;
  /** True when the foreground stderr was truncated by the executor (exact shape). */
  stderrTruncated?: boolean;
  /** Settled foreground exit code; null when the process died from a signal. */
  exitCode?: number | null;
  /** Terminating signal; null on normal exit. */
  signal?: string | null;
  /** True when the foreground result's timedOut flag was set. */
  timedOut?: boolean;
  /** True when the foreground result's aborted flag was set. */
  aborted?: boolean;
  /** The structured failure message from a ToolExecutionFailure. */
  errorMessage?: string;
  /** The failure info code (e.g. 'ABORTED', 'ABORTED_BEFORE_DISPATCH'). */
  errorCode?: string;
}
