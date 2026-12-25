//! `draft_restore` 控制载荷的解析与整体校验：形状错误绝不降级成纯文本
//! 草稿，全部失败都带来源会话地址。

use super::*;

/// Parse the optional chip array on a `draft_restore` control. A malformed
/// array must not degrade into a text-only draft (that would silently drop
/// the images); the parser rejects the whole payload with this reason.
fn draft_chips_from_payload(
    value: Option<&serde_json::Value>,
) -> Result<Option<Vec<ImageChip>>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    let Some(items) = value.as_array() else {
        return Err("chips is not an array".to_string());
    };
    let mut chips = Vec::with_capacity(items.len());
    let mut seen = std::collections::HashSet::new();
    for item in items {
        let Some(object) = item.as_object() else {
            return Err("a chip is not an object".to_string());
        };
        let display_number = object
            .get("displayNumber")
            .and_then(|v| v.as_u64())
            .and_then(|v| usize::try_from(v).ok())
            .filter(|v| *v > 0)
            .ok_or_else(|| "a chip has an invalid displayNumber".to_string())?;
        if !seen.insert(display_number) {
            return Err(format!("duplicate chip displayNumber {display_number}"));
        }
        let media_type = object
            .get("mediaType")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("chip {display_number} has no mediaType"))?;
        let data_b64 = object
            .get("dataB64")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("chip {display_number} has no dataB64"))?;
        let name = object
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .map(String::from);
        let token_ordinal = object
            .get("tokenOrdinal")
            .map(|v| {
                v.as_u64()
                    .and_then(|value| usize::try_from(value).ok())
                    .ok_or_else(|| format!("chip {display_number} has an invalid tokenOrdinal"))
            })
            .transpose()?;
        chips.push(ImageChip {
            order: None,
            element_id: ElementId::from_raw(0),
            display_number,
            token_ordinal,
            media_type: media_type.to_string(),
            data_b64: data_b64.to_string(),
            name,
        });
    }
    Ok(Some(chips))
}

/// The byte range of the `ordinal`-th exact placeholder occurrence. `None`
/// means the payload claimed a position the submitted text does not contain.
pub(super) fn nth_placeholder_range(
    text: &str,
    display_number: usize,
    ordinal: usize,
) -> Option<(usize, usize)> {
    let token = format!("[Image #{display_number}]");
    text.match_indices(&token)
        .nth(ordinal)
        .map(|(start, _)| (start, start + token.len()))
}

/// Validate a recovery payload before it touches the composer.
///
/// The recovery variant must be self-consistent:
/// - `imageCount` is the explicit claim (0 = true text-only; a literal
///   `[Image #N]` in text-only recovery is allowed);
/// - the claim must equal the chip count (an explicit `chips: []` with a
///   positive claim is malformed, not a text-only downgrade);
/// - every chip must carry its token ordinal and that occurrence must exist.
/// A failure drops the whole payload with a visible diagnostic; no chip is
/// ever silently skipped and no partial text-only draft is published.
pub(super) fn validate_recovery_restore(restore: &DraftRestore) -> Result<(), String> {
    let expected = restore
        .recovery_image_count
        .ok_or_else(|| "recovery payload has no imageCount".to_string())?;
    if expected != restore.chips.len() {
        return Err(format!(
            "recovery payload claims {expected} image(s) but carries {}",
            restore.chips.len()
        ));
    }
    if expected == 0 {
        return Ok(());
    }
    if restore.text.is_empty() {
        return Err("recovery payload claims images but has no text".to_string());
    }
    for chip in &restore.chips {
        let ordinal = chip
            .token_ordinal
            .ok_or_else(|| format!("chip [Image #{}] has no tokenOrdinal", chip.display_number))?;
        nth_placeholder_range(&restore.text, chip.display_number, ordinal).ok_or_else(|| {
            format!(
                "chip [Image #{}] occurrence {ordinal} is missing from the text",
                chip.display_number
            )
        })?;
    }
    Ok(())
}

/// A `draft_restore` payload that failed shape or contract validation.
///
/// The whole payload is rejected: it never enters the waiting queue and never
/// degrades into a text-only draft. `source_session` is the address the
/// failure is reported back to: the payload session when present; for a
/// recovery-shaped failure (`recovery == true`, or an untrusted/malformed
/// recovery flag whose mode is never accepted) the control event's envelope
/// session otherwise. `None` means the current composer is the only place to
/// surface it; legacy `recovery=false` failures keep the immediate current
/// hint.
struct DraftRestoreRejection {
    source_session: Option<String>,
    reason: String,
}

fn reject_draft_restore(
    source_session: Option<&str>,
    reason: impl Into<String>,
) -> DraftRestoreRejection {
    DraftRestoreRejection {
        source_session: source_session.map(String::from),
        reason: reason.into(),
    }
}

/// Parse one `draft_restore` control into the single draft it may enqueue.
///
/// The source address is resolved before any payload field is parsed, so even
/// an early shape error can be routed back to the owning session instead of
/// the current composer. Every typed field is checked explicitly: an explicit
/// non-bool `recovery` is malformed rather than a silent legacy downgrade, and
/// a non-string `text` is the same failure as a missing one. `Ok(None)`
/// preserves only the legacy no-`text` no-op; `Err` rejects the whole payload.
fn parse_draft_restore(
    ev: &PresentationEvent,
) -> Result<Option<DraftRestore>, DraftRestoreRejection> {
    let payload_session = ev
        .payload
        .get("sessionId")
        .and_then(|v| v.as_str())
        .filter(|id| !id.is_empty())
        .map(String::from);
    let recovery = match ev.payload.get("recovery") {
        None => false,
        Some(serde_json::Value::Bool(value)) => *value,
        Some(_) => {
            // The mode is untrusted (the payload is rejected, never admitted as
            // recovery data), but the event still has a source: keep the payload
            // address first and fall back to the envelope so a malformed flag
            // cannot make the error land in the current session.
            return Err(reject_draft_restore(
                payload_session.as_deref().or(ev.session_id.as_deref()),
                "recovery is not a boolean",
            ));
        }
    };
    let session_id = payload_session.or_else(|| {
        if recovery {
            ev.session_id.clone()
        } else {
            None
        }
    });
    let source_session = if recovery { session_id.clone() } else { None };
    let text = match ev.payload.get("text") {
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(_) | None => {
            // A recovery claim without usable text must be diagnosed; the
            // legacy family keeps its historical silent no-op.
            if recovery {
                return Err(reject_draft_restore(
                    source_session.as_deref(),
                    "recovery payload has no text",
                ));
            }
            return Ok(None);
        }
    };
    let chips = draft_chips_from_payload(ev.payload.get("chips"))
        .map_err(|reason| reject_draft_restore(source_session.as_deref(), reason))?
        .unwrap_or_default();
    let diagnostics = match ev.payload.get("diagnostics") {
        None => Vec::new(),
        Some(value) => {
            let Some(items) = value.as_array() else {
                return Err(reject_draft_restore(
                    source_session.as_deref(),
                    "diagnostics is not an array",
                ));
            };
            let mut messages = Vec::with_capacity(items.len());
            for item in items {
                let Some(message) = item.as_str().filter(|m| !m.is_empty()) else {
                    return Err(reject_draft_restore(
                        source_session.as_deref(),
                        "a diagnostic is not a non-empty string",
                    ));
                };
                messages.push(message.to_string());
            }
            messages
        }
    };
    let recovery_image_count = match ev.payload.get("imageCount") {
        None => None,
        Some(value) => match value.as_u64().and_then(|v| usize::try_from(v).ok()) {
            Some(count) => Some(count),
            None => {
                return Err(reject_draft_restore(
                    source_session.as_deref(),
                    "imageCount is not a non-negative integer",
                ));
            }
        },
    };
    if recovery {
        // Diagnostic-only: typed, source-addressed, never an empty text draft.
        // It cannot also carry a draft payload.
        if !diagnostics.is_empty() && (!text.is_empty() || !chips.is_empty()) {
            return Err(reject_draft_restore(
                source_session.as_deref(),
                "diagnostic-only recovery also carries a draft",
            ));
        }
        if diagnostics.is_empty() && text.is_empty() {
            return Err(reject_draft_restore(
                source_session.as_deref(),
                "recovery payload has no draft",
            ));
        }
    } else if !diagnostics.is_empty() {
        return Err(reject_draft_restore(
            source_session.as_deref(),
            "legacy draft_restore cannot carry diagnostics",
        ));
    }
    let restore = DraftRestore {
        references: Vec::new(),
        text,
        chips,
        session_id,
        recovery,
        recovery_image_count,
        diagnostics,
        ..DraftRestore::default()
    };
    if restore.recovery
        && let Err(reason) = validate_recovery_restore(&restore)
    {
        return Err(reject_draft_restore(restore.session_id.as_deref(), reason));
    }
    Ok(Some(restore))
}

impl TimelineModel {
    /// 处理一个 `draft_restore` 控制：合法载荷进统一恢复队列；形状/契约
    /// 失败则整体拒绝 —— 带来源会话的失败转成诊断型条目（在原会话当前时
    /// 以 error hint 展示），无来源的旧路径保留即时 hint。
    pub(crate) fn apply_draft_restore_control(&mut self, ev: &PresentationEvent) {
        match parse_draft_restore(ev) {
            Ok(Some(restore)) => self.recovery.draft_restore.push(restore),
            Ok(None) => {}
            Err(rejection) => {
                let diagnostic = format!("{}: {}", tr(k::DRAFT_RECOVERY_INVALID), rejection.reason);
                match rejection.source_session {
                    Some(session_id) => self.recovery.draft_restore.push(DraftRestore {
                        session_id: Some(session_id),
                        recovery: true,
                        recovery_image_count: Some(0),
                        diagnostics: vec![diagnostic],
                        ..DraftRestore::default()
                    }),
                    None => {
                        self.command_hint = Some(CommandHint::new(diagnostic, HintOutcome::Error));
                        self.dirty = true;
                    }
                }
            }
        }
    }
}
