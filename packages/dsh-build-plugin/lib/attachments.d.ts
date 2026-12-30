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
 * so the composer skips preflight and defers to the host. */
export declare function attachmentImageLimits(store: AttachmentStoreLike | undefined): ImageLimitsPayload | undefined;
/** Official DSH admission seam signature (@deepseek-ai/dsh-attachment). */
export type AdmitEncodedImages = (attachments: AttachmentStoreLike, images: readonly {
    mediaType: string;
    data: string;
    name?: string;
}[]) => Promise<readonly AdmittedImageRefLike[]>;
export type ImageSubmitOutcome = {
    kind: 'submitted';
    refCount: number;
} | {
    kind: 'text-only';
} | {
    kind: 'unavailable';
    reason: string;
    canSendText: boolean;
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
 * text-only choice we must not treat those anchors as prose (that would send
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
 * - Only explicit text-only delivery strips owned anchors. An image-only
 *   draft can never create a phantom text prompt.
 */
export declare function submitWithImages(deps: {
    store: AttachmentStoreLike | undefined;
    textOnly?: boolean;
    admit: AdmitEncodedImages;
    submit: (content: unknown[], meta?: Record<string, unknown>) => boolean | void;
    text: string;
    images: readonly SubmitImagePayload[];
    notify: (text: string) => void;
    log: (line: string) => void;
}): Promise<ImageSubmitOutcome>;
