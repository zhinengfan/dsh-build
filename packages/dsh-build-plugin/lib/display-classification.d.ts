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
import type { DisplayHint, PresentationEvent } from './types.js';
/**
 * The one classifier: `undefined` = keep the existing node semantics (human,
 * assistant, tool, turn/step, compaction, approval, retry, todo, job facts).
 */
export declare function classifyDisplayHint(event: SessionEvent, projected: PresentationEvent): DisplayHint | undefined;
