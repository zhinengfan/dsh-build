import { lastAssistantStreamChunk } from '@deepseek-ai/dsh-llm';
import type { SessionEvent } from '@deepseek-ai/dsh-session';
import { t } from '../i18n.js';
import type { JsonValue } from '../types.js';

type Fields = Record<string, JsonValue>;
type Settlement = Extract<SessionEvent, { type: 'assistant/message' | 'assistant/attempt' }>;

export const diagnosticLimit = 16 * 1024;

function safeDiagnostic(text: string): string | undefined {
  if (text.length > diagnosticLimit) return;
  const clean = text.replace(/(?:\x1b\[|\x9b)[0-?]*[ -/]*[@-~]/gu, '');
  const visible = clean.replace(/\p{Cf}/gu, '');
  // Other terminal strings can conceal arbitrary payloads. A trailing CSI has no payload.
  if (/[\x1b\x90\x98\x9d-\x9f]|\x9b(?!$)/u.test(visible)) return;
  const line = visible.replace(/[\p{Cc}\u2028\u2029]/gu, ' ');
  if (/authorization|cookie|bearer\s|basic\s+[a-z0-9+/]{8}|(?:api[-_ ]?key|token|secret|password|credentials?|signature)["']?(?:\s*[:=]|\s+["']?[\w/+.-]{8})/iu.test(line)) return;
  if (/(?:^|[^a-z0-9])(?:sk[-_]|gh[pousr]_|github_pat_|xox[baprs]-|(?:AKIA|ASIA)[A-Z0-9]{16})/iu.test(line)) return;
  // Start variable-length runs at their delimiters, never at each possible suffix.
  if (/:\/\/[^\s/]+@|[?&][^\s=?&]+[?&]?=|[?&]{2}=/u.test(line)) return;
  if (/(?:^|[^\w-])(?=[\w-]*eyJ[\w-])[\w-]+\.[\w-]+\./iu.test(line)) return;
  if (/-----BEGIN /iu.test(line) && /PRIVATE KEY/iu.test(line)) return;
  return visible === clean ? line : clean.replace(/[\p{Cc}\p{Cf}\p{Bidi_Control}\u2028\u2029]/gu, ' ');
}

export function sensitiveDiagnostic(text: string): boolean {
  return safeDiagnostic(text) === undefined;
}

export function diagnosticText(text: string): string {
  const clean = safeDiagnostic(text);
  if (clean === undefined) return t('model.diagnostic_hidden');
  return clean.length > 2048 ? clean.slice(0, 2048) + '…' : clean;
}

function diagnosticIds(value: unknown): Fields {
  const ids: Fields = {};
  if (!value || typeof value !== 'object') return ids;
  for (const key of ['requestId', 'traceId']) {
    const id = (value as Fields)[key];
    if (typeof id === 'string' && id.length <= 256 && /^[\w.:/-]{1,256}$/u.test(id) && !sensitiveDiagnostic(id)) ids[key] = id;
  }
  return ids;
}

export function failureFacts(value: unknown): Fields {
  const facts = diagnosticIds(value);
  if (typeof value === 'string') return { message: diagnosticText(value) };
  if (!value || typeof value !== 'object') return facts;
  const { message, code, status, offloadImages, providerRetryAfterMs } = value as Fields;
  if (typeof message === 'string') facts.message = diagnosticText(message);
  if (typeof code === 'string' && code.length <= 96 && /^[\w.-]{1,96}$/u.test(code) && !sensitiveDiagnostic(code)) facts.code = code;
  if (typeof status === 'number' && Number.isInteger(status) && status >= 100 && status <= 599) facts.status = status;
  if (typeof offloadImages === 'number' && Number.isSafeInteger(offloadImages) && offloadImages > 0) facts.offloadImages = offloadImages;
  if (typeof providerRetryAfterMs === 'number' && Number.isFinite(providerRetryAfterMs) && providerRetryAfterMs >= 0) {
    facts.providerRetryAfterMs = providerRetryAfterMs;
  }
  return facts;
}

export function settlementFacts({ data }: Settlement): Fields {
  const facts: Fields = {};
  if (!Array.isArray(data.stream)) return facts;
  try {
    const terminal = lastAssistantStreamChunk(data.stream, 'finish');
    const reason = terminal?.reason;
    if (!reason || typeof reason.kind !== 'string') return facts;
    const ids = reason.kind === 'error' || reason.kind === 'aborted'
      ? failureFacts(reason.failure) : diagnosticIds(terminal);
    const finish: Fields = { kind: diagnosticText(reason.kind), ...ids };
    if (reason.kind === 'max-tokens' && typeof reason.maxTokens === 'number'
      && Number.isSafeInteger(reason.maxTokens) && reason.maxTokens > 0) {
      finish.maxTokens = reason.maxTokens;
    }
    facts.finish = finish;
  } catch {
    // Malformed archived streams supply no diagnostic metadata.
  }
  return facts;
}

/** The launcher can fail before the interactive login surface exists. */
export function startupDiagnostic(error: unknown, profile?: string): string {
  let cause = error;
  const seen = new Set<unknown>();
  while (cause && typeof cause === 'object' && seen.size < 16 && !seen.has(cause)) {
    seen.add(cause);
    const { code, message } = cause as { code?: unknown; message?: unknown };
    const bounded = typeof message === 'string' && message.length <= diagnosticLimit;
    if (code === 'MISSING_CREDENTIAL' || code === 'INVALID_CREDENTIAL'
      || (bounded && /(?:no (?:api key|credential) for provider|missing[_ ]credential|credentials? (?:service )?(?:is )?\(?required)/iu.test(message))) {
      const ref = bounded ? /\b[A-Z][A-Z0-9_]{1,80}_(?:API_KEY|TOKEN)\b/u.exec(message)?.[0] : undefined;
      const context = [profile && /^[\w.-]{1,80}$/u.test(profile) ? profile : undefined, ref].filter(Boolean);
      return t('model.startup_credentials', { context: context.length ? ' (' + context.join(' · ') + ')' : '' });
    }
    cause = (cause as Error).cause;
  }
  return diagnosticText(error instanceof Error ? error.message : String(error));
}
