/**
 * dsh-build — image-paste submit path (TS side of the composer chips).
 *
 * The Rust TUI reads the clipboard and returns `submit` actions whose
 * `images` carry ENCODED image bytes (canonical base64 + declared media
 * type). This module owns the host-facing half of the pipeline:
 *
 *   images → ctx.get('attachments') → official admitEncodedImages seam
 *          → `{type:'image', attachment: ref}` content blocks + text block
 *          → createUserMessage → agent.followup
 *
 * Authority and constraints:
 * - `admitEncodedImages(attachments, images)` is the OFFICIAL DSH admission
 *   (@deepseek-ai/dsh-attachment, admission.d.ts:14 — enforced canonical
 *   base64, batch count/byte limits, media-type and per-image validation).
 *   The ImageAttachmentRef it returns is the ONLY thing that goes into the
 *   message content — the durable copy lives in the attachments store, never
 *   in the TUI or this plugin (no second truth).
 * Degradation is visible: when the attachments store is not
 *   composed (the `ctx.get('attachments')` handle is missing — a deployment
 *   choice, see the UX backlog 降级语义), the message falls back to a
 *   text-only submit (grok's downgrade semantics) AND a `command_result`
 *   notice says so. Admission refusals (AttachmentError codes such as
 *   IMAGE_TOO_LARGE / TOO_MANY_IMAGES / INVALID_IMAGE_BASE64) are surfaced
 *   as `command_result` and the message is NOT sent — no silent text-only
 *   substitution that would pretend the images never existed.
 * Rust only ever saw presentation-domain bytes: by the time
 *   a ref exists, the bytes belong to DSH.
 */
/** One clipboard image as delivered by the Rust TUI (types.ts contract). */
export interface SubmitImagePayload {
    mediaType: string;
    data: string;
    order?: number;
    name?: string;
    /**
     * The composer chip's display number at submit time (`[Image #N]`), carried
     * by the Rust producer. Recovery must not re-derive it from the text: the
     * text may itself contain a literal `[Image #N]`.
     */
    displayNumber?: number;
    /**
     * Zero-based occurrence of this chip's exact placeholder in the submitted
     * text. The text can contain literal placeholders with the same number, so
     * the occurrence (not `indexOf`) is the stable position identity.
     */
    tokenOrdinal?: number;
}
/** One composer image identity carried in the normal UserMessage meta namespace. */
export interface ComposerImageIdentity {
    /** Index of the image content block in the submitted message. */
    blockIndex: number;
    /** Display number rendered by the composer chip/placeholder. */
    displayNumber: number;
    /** Zero-based occurrence of `[Image #displayNumber]` in the submitted text. */
    tokenOrdinal: number;
}
/** The normal UserMessage meta key used for composer recovery identity. */
export declare const COMPOSER_META_KEY = "dsh-build/composer";
/**
 * Build the normal UserMessage meta that preserves the composer's image
 * presentation identity. The message content is untouched (no base64 copy,
 * no synthetic blocks); this only records which placeholder token belonged to
 * which image block.
 *
 * Returns `undefined` unless every image carries a valid identity, so a
 * malformed producer never manufactures a partial mapping.
 */
export declare function composerImageMeta(images: readonly SubmitImagePayload[]): Record<string, unknown> | undefined;
/** The `ImageAttachmentRef` face this module consumes (duck-typed). */
export interface AdmittedImageRefLike {
    attachmentId: string;
    mediaType: string;
    bytes: number;
    width: number;
    height: number;
    name?: string;
}
/** The `AttachmentStore` face this module consumes (duck-typed — the same
 * shape the seam smoke checks: `ctx.get('attachments')` with `saveImages`). */
export interface AttachmentStoreLike {
    saveImages: (inputs: readonly unknown[]) => Promise<readonly AdmittedImageRefLike[]>;
}
/**
 * Runtime image limits as carried to the Rust preflight (`chat_start`
 * `imageLimits`). The values are presentation numbers only —
 * the authoritative gate stays the official DSH admission at submit time.
 */
export interface ImageLimitsPayload {
    maxImageBytes: number;
    maxImagesPerMessage: number;
}
/** Read the store's `imageLimits` face (dsh-attachment `AttachmentStore`
 * exposes `imageLimits` — the limit constants are deployment-resolved and may
 * change without a TUI rebuild). Malformed/absent values yield `undefined`
 * and the Rust side falls back to the store defaults, so an unreadable DTO is
 * never stricter than the host gate. */
export declare function attachmentImageLimits(store: AttachmentStoreLike | undefined): ImageLimitsPayload | undefined;
/** Official DSH admission seam signature (@deepseek-ai/dsh-attachment). */
export type AdmitEncodedImages = (attachments: AttachmentStoreLike, images: readonly {
    mediaType: string;
    data: string;
    name?: string;
}[]) => Promise<readonly AdmittedImageRefLike[]>;
/** What happened to one image-carrying submit.
 *
 * `degraded.textSent` is the delivery fact the receipt must respect: the
 * approved no-store fallback sends the text alone, so the caller may consume
 * the pending composer copy but must never put the already-sent text back;
 * the unsent image chips still belong to the user and come back chip-only.
 * An image-only degraded draft sent nothing (`textSent: false`), so its whole
 * draft stays restorable. */
export type ImageSubmitOutcome = {
    kind: 'submitted';
    refCount: number;
} | {
    kind: 'degraded';
    refCount: 0;
    textSent: boolean;
    reason: string;
} | {
    kind: 'rejected';
    reason: string;
} | {
    kind: 'dropped';
    reason: string;
};
/**
 * Remove only the placeholder occurrences owned by the submitted images.
 *
 * The Rust composer keeps `[Image #N]` anchors in the outgoing text, so an
 * image-only draft arrives as `"[Image #1] "` rather than `""`. For the
 * no-store fallback we must not treat those anchors as prose (that would send
 * a phantom text message with no image). `tokenOrdinal` identifies one exact
 * occurrence, so a literal `[Image #N]` the user typed is preserved.
 */
export declare function stripSubmittedImageAnchors(text: string, images: readonly SubmitImagePayload[]): string;
/**
 * Submit the draft text plus admitted image content blocks.
 *
 * - `text` is the outgoing composer text verbatim (placeholder tokens
 *   `[Image #N]` included — grok semantics: inline anchors for the model).
 * - `images` are the clipboard images in chip order; admission preserves
 *   order, and content blocks are assembled image-first, text-last.
 * - A text block is only appended for non-empty text: an image-only message
 *   carries exactly its image blocks.
 * - `submit` is the caller-provided final hop: it wraps the content blocks
 *   in a DSH user message (`createUserMessage`, `source: {kind:'user'}`) and
 *   hands it to `agent.followup`. It may RETURN `false` to decline delivery —
 *   the session's liveness must be re-checked at this exact point, because
 *   admission is the one async window between enqueue and followup (teardown
 *   during admission already ran cancel/whenIdle/flush; a followup after that
 *   would start a new turn against a stale agent). A declined submit yields
 *   the `dropped` outcome and reaches nobody.
 * - With no attachments store the approved fallback sends non-empty text
 *   alone and drops the images: `degraded.textSent: true` says that text was
 *   delivered, so the caller must consume the pending copy without restoring
 *   that text while still bringing the unsent chips back (chip-only restore).
 *   An image-only draft sends nothing (`textSent: false`) and stays fully
 *   restorable. Both notices say the images were not sent and that the image
 *   draft was kept.
 * - `notify` receives the user-facing Chinese feedback lines (the caller
 *   renders them as `command_result` — degraded/refused submits must be
 *   visible).
 * - `log` receives diagnostic lines (host logger only, never stdout —
 *   the terminal belongs to the TUI).
 */
export declare function submitWithImages(deps: {
    store: AttachmentStoreLike | undefined;
    admit: AdmitEncodedImages;
    submit: (content: unknown[], meta?: Record<string, unknown>) => boolean | void;
    text: string;
    images: readonly SubmitImagePayload[];
    notify: (text: string) => void;
    log: (line: string) => void;
}): Promise<ImageSubmitOutcome>;
