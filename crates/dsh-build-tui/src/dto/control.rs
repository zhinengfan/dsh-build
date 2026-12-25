//! Deserialize-only views over the `chat_start` / `display_config` control
//! payloads.
//!
//! These views are ephemeral: the existing timeline arm decodes once, applies
//! the fields in the existing order, and drops the value. They are never stored
//! on an event or on the model and never become a second message state. The
//! raw `PresentationEvent.payload` is left untouched, so unknown future keys
//! and unknown kinds still reach the generic fallback path.
//!
//! ## Compatibility policy (matches the per-field reads this replaces)
//!
//! Every field is optional and an absent field or a present-but-wrong-typed
//! field decodes as `None`; that mirrors the old `as_str` / `as_u64` /
//! `as_i64` / `as_bool` reads. One malformed field therefore cannot reject the
//! whole event or its valid siblings. A non-object top-level payload decodes as
//! all-absent. Open vocabularies (`preset`, `items`, nested thinking strings)
//! are kept opaque; `display_config.version` is deliberately not read, as
//! before.
//!
//! Unknown keys are ignored by serde (no `deny_unknown_fields`, no
//! `serde(other)`, no kind enum). This preserves today's leniency; it is not a
//! claim that every malformed control payload is safe.

use serde::Deserialize;

use super::JsonValue;

/// Wire view of one `chat_start` control payload.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatStart {
    /// Raw identity string (the consumer filters an empty id, as today).
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) session_id: Option<String>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) cwd: Option<String>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) title: Option<String>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) generation: Option<u64>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) startup_screen_mode: Option<String>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) tz_offset_minutes: Option<i64>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) image_limits: Option<ChatStartImageLimits>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) parent_session: Option<String>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) parent_title: Option<String>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) branch_source: Option<ChatStartBranchSource>,
    /// Raw u64; the consumer keeps its existing `u32::try_from` gate.
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) replay_through_seq: Option<u64>,
}

/// Source of the branch operation that opened this window.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct ChatStartBranchSource {
    pub(crate) id: String,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) title: Option<String>,
}

/// Wire view of `chat_start.imageLimits` (converted immediately into the
/// runtime [`crate::tui::ImageLimits`]; this type is never stored).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatStartImageLimits {
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) max_image_bytes: Option<u64>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) max_images_per_message: Option<u64>,
}

impl ChatStart {
    /// Decode a `chat_start` payload. Non-object payloads and every malformed
    /// field degrade exactly like the previous per-field reads.
    pub(crate) fn from_payload(payload: &JsonValue) -> Self {
        // Serde also accepts a JSON array as a positional struct (field order),
        // which would invent values for a non-object payload. The old
        // `payload.get(key)` reads were object-only, so reject that shape first.
        if !payload.is_object() {
            return Self::default();
        }
        serde_json::from_value(payload.clone()).unwrap_or_default()
    }
}

/// Wire view of one `display_config` control payload.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DisplayConfig {
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) theme: Option<crate::theme::ThemeId>,
    /// Open TS-owned preset vocabulary; stored verbatim (empty string included).
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) preset: Option<String>,
    /// Open TS-owned item map. `Some` (including an empty object) replaces the
    /// model map; a present non-object stays `None` and keeps the previous map.
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) items: Option<serde_json::Map<String, JsonValue>>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) minimal: Option<DisplayMinimal>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) thinking: Option<DisplayThinking>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) timeline: Option<DisplayTimeline>,
}

/// Wire view of `display_config.minimal`. `showTurn` is intentionally not
/// decoded (removed the Minimal TurnHead; `turnBoundary` rides `items`).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DisplayMinimal {
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) show_tool: Option<bool>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) show_thinking: Option<bool>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) show_step: Option<bool>,
    /// Legacy fallback for `thinking.default` (compat, not a second source).
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) thinking_collapsed: Option<bool>,
}

/// Wire view of `display_config.thinking`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub(crate) struct DisplayThinking {
    #[serde(rename = "default", default, deserialize_with = "lenient::opt")]
    pub(crate) default_mode: Option<String>,
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) revision: Option<u64>,
}

/// Wire view of `display_config.timeline`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub(crate) struct DisplayTimeline {
    #[serde(default, deserialize_with = "lenient::opt")]
    pub(crate) enabled: Option<bool>,
}

impl DisplayConfig {
    /// Decode a `display_config` payload. Non-object payloads and every
    /// malformed field degrade exactly like the previous per-field reads.
    pub(crate) fn from_payload(payload: &JsonValue) -> Self {
        // Reject a non-object shape before serde: an array would otherwise be
        // accepted as a positional struct and invent values.
        if !payload.is_object() {
            return Self::default();
        }
        serde_json::from_value(payload.clone()).unwrap_or_default()
    }
}

/// The one lenient field helper: decode the field's own JSON value, and treat
/// any shape/type error as `None`. Absent fields are handled by `#[serde(default)]`.
mod lenient {
    use serde::de::DeserializeOwned;
    use serde::{Deserialize, Deserializer};

    use crate::dto::JsonValue;

    pub(super) fn opt<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
    where
        D: Deserializer<'de>,
        T: DeserializeOwned,
    {
        let value = JsonValue::deserialize(deserializer)?;
        // Serde can decode a struct from a JSON array (positional fields); the
        // old `as_*` / `as_object` reads never accepted an array, so treat it
        // as absent instead of inventing field values.
        if value.is_array() {
            return Ok(None);
        }
        Ok(serde_json::from_value(value).ok())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn chat_start_decodes_the_current_producer_shape() {
        let payload = json!({
            "sessionId": "session-1",
            "cwd": "/repo/dsh-build",
            "title": "Fixture Session",
            "startupScreenMode": "minimal",
            "tzOffsetMinutes": -480,
            "imageLimits": { "maxImageBytes": 1048576, "maxImagesPerMessage": 3 },
            "parentSession": "parent-1",
            "parentTitle": "Parent",
            "branchSource": { "id": "source-1", "title": "Source" },
            "replayThroughSeq": 12,
            "futureKey": { "still": "raw" },
        });

        let view = ChatStart::from_payload(&payload);

        assert_eq!(view.session_id.as_deref(), Some("session-1"));
        assert_eq!(view.cwd.as_deref(), Some("/repo/dsh-build"));
        assert_eq!(view.title.as_deref(), Some("Fixture Session"));
        assert_eq!(view.generation, None, "chat_start normally omits it");
        assert_eq!(view.startup_screen_mode.as_deref(), Some("minimal"));
        assert_eq!(view.tz_offset_minutes, Some(-480));
        let limits = view.image_limits.expect("limits object decodes");
        assert_eq!(limits.max_image_bytes, Some(1_048_576));
        assert_eq!(limits.max_images_per_message, Some(3));
        assert_eq!(view.parent_session.as_deref(), Some("parent-1"));
        assert_eq!(view.parent_title.as_deref(), Some("Parent"));
        let source = view.branch_source.expect("branch source decodes");
        assert_eq!(source.id, "source-1");
        assert_eq!(source.title.as_deref(), Some("Source"));
        assert_eq!(view.replay_through_seq, Some(12));
    }

    #[test]
    fn non_object_payloads_decode_as_all_absent() {
        for payload in [
            json!("chat_start"),
            json!(["chat_start", "/repo", "title"]),
            json!([1, 2]),
            json!(null),
            json!(7),
        ] {
            assert_eq!(ChatStart::from_payload(&payload), ChatStart::default());
            assert_eq!(
                DisplayConfig::from_payload(&payload),
                DisplayConfig::default()
            );
        }
    }

    #[test]
    fn chat_start_wrong_typed_fields_degrade_independently() {
        let payload = json!({
            "sessionId": 7,
            "cwd": "/valid-sibling",
            "title": false,
            "generation": -1,
            "startupScreenMode": [],
            "tzOffsetMinutes": 1.5,
            "imageLimits": { "maxImageBytes": "big", "maxImagesPerMessage": 3 },
            "parentSession": null,
            "parentTitle": {},
            "branchSource": { "id": false },
            "replayThroughSeq": 4_294_967_296u64,
        });

        let view = ChatStart::from_payload(&payload);

        assert_eq!(view.session_id, None);
        assert_eq!(
            view.cwd.as_deref(),
            Some("/valid-sibling"),
            "sibling survives"
        );
        assert_eq!(view.title, None);
        assert_eq!(view.generation, None, "negative number is not u64");
        assert_eq!(view.startup_screen_mode, None);
        assert_eq!(view.tz_offset_minutes, None, "float is not i64");
        let limits = view.image_limits.expect("the object itself is valid");
        assert_eq!(limits.max_image_bytes, None);
        assert_eq!(limits.max_images_per_message, Some(3));
        assert_eq!(view.parent_session, None);
        assert_eq!(view.parent_title, None);
        assert_eq!(view.branch_source, None);
        assert_eq!(
            view.replay_through_seq,
            Some(4_294_967_296),
            "u32 narrowing stays at the consumer"
        );
        assert_eq!(
            ChatStart::from_payload(&json!({ "imageLimits": [] })),
            ChatStart::default(),
            "a present non-object limits value is absent, not a hard failure"
        );
    }

    #[test]
    fn empty_strings_are_preserved_for_the_consumer_filters() {
        let view = ChatStart::from_payload(&json!({
            "sessionId": "",
            "cwd": "",
            "title": "",
            "parentSession": "",
            "parentTitle": "",
        }));
        assert_eq!(view.session_id.as_deref(), Some(""));
        assert_eq!(view.cwd.as_deref(), Some(""));
        assert_eq!(view.title.as_deref(), Some(""));
        assert_eq!(view.parent_session.as_deref(), Some(""));
        assert_eq!(view.parent_title.as_deref(), Some(""));
    }

    #[test]
    fn display_config_decodes_the_current_producer_shape() {
        let payload = json!({
            "version": 2,
            "preset": "custom",
            "items": { "user": true, "unknownFallback": false, "contextInjection": true },
            "minimal": {
                "showTool": true,
                "showThinking": false,
                "showTurn": false,
                "showStep": true,
                "thinkingCollapsed": true,
            },
            "thinking": { "default": "expanded", "revision": 3 },
            "timeline": { "enabled": true },
            "futureKey": "raw",
        });

        let view = DisplayConfig::from_payload(&payload);

        assert_eq!(view.preset.as_deref(), Some("custom"));
        let items = view.items.expect("items object decodes");
        assert_eq!(items.get("user").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            items.get("unknownFallback").and_then(|v| v.as_bool()),
            Some(false)
        );
        let minimal = view.minimal.expect("minimal object decodes");
        assert_eq!(minimal.show_tool, Some(true));
        assert_eq!(minimal.show_thinking, Some(false));
        assert_eq!(minimal.show_step, Some(true));
        assert_eq!(minimal.thinking_collapsed, Some(true));
        let thinking = view.thinking.expect("thinking object decodes");
        assert_eq!(thinking.default_mode.as_deref(), Some("expanded"));
        assert_eq!(thinking.revision, Some(3));
        assert_eq!(view.timeline.expect("timeline decodes").enabled, Some(true));
    }

    #[test]
    fn display_config_malformed_shapes_and_siblings_are_independent() {
        let view = DisplayConfig::from_payload(&json!({
            "preset": 3,
            "items": ["user"],
            "minimal": {
                "showTool": "no",
                "showThinking": false,
                "showStep": 1,
                "thinkingCollapsed": 0,
            },
            "thinking": { "default": 7, "revision": "3" },
            "timeline": { "enabled": 1 },
        }));

        assert_eq!(view.preset, None);
        assert_eq!(view.items, None, "non-object keeps the previous map");
        let minimal = view.minimal.expect("the minimal object itself is valid");
        assert_eq!(minimal.show_tool, None, "wrong-typed bool is absent");
        assert_eq!(minimal.show_thinking, Some(false), "sibling survives");
        assert_eq!(minimal.show_step, None);
        assert_eq!(minimal.thinking_collapsed, None);
        let thinking = view.thinking.expect("the thinking object itself is valid");
        assert_eq!(thinking.default_mode, None);
        assert_eq!(thinking.revision, None);
        assert_eq!(
            view.timeline.expect("timeline object is valid").enabled,
            None
        );

        assert_eq!(
            DisplayConfig::from_payload(&json!({ "minimal": "no", "thinking": [], "timeline": 4 })),
            DisplayConfig::default(),
            "non-object nested values are absent, not hard failures"
        );
    }

    #[test]
    fn present_empty_item_map_is_authoritative_but_absent_is_not() {
        let empty = DisplayConfig::from_payload(&json!({ "items": {} }));
        assert_eq!(
            empty.items.expect("present empty object decodes").len(),
            0,
            "an empty map still clears the model map"
        );
        assert_eq!(
            DisplayConfig::from_payload(&json!({ "items": "nope" })).items,
            None
        );
    }
}
