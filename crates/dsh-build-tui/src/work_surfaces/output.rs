//! Coordinates always refer to the producer bytes, before any display filtering.

use super::JobChunkDto;

fn end(chunk: &JobChunkDto) -> u64 {
    chunk.at.saturating_add(chunk.text.len() as u64)
}

/// Replays can overlap a previously received chunk. Identical text at two
/// different offsets is two real writes. Never deduplicate by its contents.
pub(crate) fn merge(
    chunks: &mut Vec<JobChunkDto>,
    incoming: impl IntoIterator<Item = JobChunkDto>,
) {
    let old_len = chunks.len();
    chunks.extend(incoming);
    if old_len == chunks.len() {
        return;
    }
    let tail = &chunks[old_len.saturating_sub(1)..];
    if tail.windows(2).all(|w| end(&w[0]) <= w[1].at) && !tail.iter().any(|c| c.text.is_empty()) {
        return;
    }
    let start = if tail.windows(2).any(|w| w[0].at > w[1].at) {
        chunks.sort_by_key(|c| c.at);
        0
    } else {
        old_len
    };
    let mut cursor = start.checked_sub(1).map(|i| end(&chunks[i])).unwrap_or(0);
    let mut index = 0;
    chunks.retain_mut(|chunk| {
        index += 1;
        if index <= start {
            return true;
        }
        if end(chunk) <= cursor || chunk.text.is_empty() {
            return false;
        }
        if chunk.at < cursor {
            let cut = chunk.text.ceil_char_boundary((cursor - chunk.at) as usize);
            chunk.text.drain(..cut);
            chunk.at += cut as u64;
            chunk.gap_before = chunk.at > cursor;
        }
        cursor = end(chunk);
        !chunk.text.is_empty()
    });
}

/// The inspector mirrors the host's retention window, even for jobs that run
/// indefinitely. A ring can trim the head inside its last remaining chunk.
pub(crate) fn retain_from(chunks: &mut Vec<JobChunkDto>, earliest: u64) {
    let count = chunks.partition_point(|c| end(c) <= earliest);
    chunks.drain(..count);
    if let Some(head) = chunks.first_mut().filter(|c| c.at < earliest) {
        let cut = head.text.ceil_char_boundary((earliest - head.at) as usize);
        head.text.drain(..cut);
        head.at += cut as u64;
        head.gap_before = true;
    }
}

/// Plain text for display and copy. Discard CSI, OSC (including clipboard
/// commands), DCS and other terminal strings, and bidi overrides. A malformed
/// escape cannot swallow subsequent lines.
pub(crate) fn plain(text: &str) -> String {
    #[derive(Clone, Copy)]
    enum State {
        Text,
        Esc,
        Csi,
        String,
        StringEsc,
    }
    use State::*;
    let mut state = Text;
    let mut result = std::string::String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' && chars.peek() == Some(&'\n') {
            result.push('\r');
            continue;
        }
        state = match (state, c) {
            (_, '\n') => {
                result.push('\n');
                Text
            }
            (String | StringEsc, '\x07' | '\u{9c}') | (StringEsc, '\\') => Text,
            (String | StringEsc, '\x1b') => StringEsc,
            (String | StringEsc, _) => String,
            (_, '\x1b') => Esc,
            (Esc, '[') | (_, '\u{9b}') => Csi,
            (Esc, ']' | 'P' | 'X' | '^' | '_') | (_, '\u{90}' | '\u{98}' | '\u{9d}'..='\u{9f}') => {
                String
            }
            (Esc, ' '..='/') => Esc,
            (Esc, '0'..='~') | (Csi, '@'..='~') => Text,
            (Csi, ' '..='?') => Csi,
            (_, '\t') => {
                result.push(c);
                Text
            }
            (_, '\r') => {
                result.push('\n');
                Text
            }
            (
                _,
                '\u{061c}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}',
            ) => Text,
            _ if c.is_control() => Text,
            _ => {
                result.push(c);
                Text
            }
        }
    }
    result
}

/// Only edit the cloned presenter DTO. The raw Session event stays intact for
/// identity, replay and byte coordinates.
pub(crate) fn clean_presenter(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(text) if text.chars().any(|c| {
            (c.is_control() && c != '\n' && c != '\t') ||
            matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        }) => *text = plain(text),
        serde_json::Value::Array(items) => items.iter_mut().for_each(clean_presenter),
        serde_json::Value::Object(object) => object.values_mut().for_each(clean_presenter),
        _ => {}
    }
}

pub(crate) struct OutputLine {
    pub at: u64,
    pub channel: Option<String>,
    pub text: String,
    pub delimiter: &'static str,
    pub gap: bool,
}

/// Stitch before filtering: even a CRLF or terminal escape may span writes.
pub(crate) fn lines(chunks: &[JobChunkDto]) -> Vec<OutputLine> {
    let mut lines = Vec::new();
    let mut rest = chunks;
    let mut previous_end = None;
    while let Some((head, tail)) = rest.split_first() {
        let mut raw = head.text.clone();
        let mut next = end(head);
        rest = tail;
        while let Some((more, tail)) = rest.split_first() {
            if more.at != next || more.gap_before || more.channel != head.channel {
                break;
            }
            raw.push_str(&more.text);
            next = end(more);
            rest = tail;
        }
        let mut at = head.at;
        for segment in raw.split_inclusive('\n') {
            let (body, delimiter) = if let Some(s) = segment.strip_suffix("\r\n") {
                (s, "\r\n")
            } else if let Some(s) = segment.strip_suffix('\n') {
                (s, "\n")
            } else {
                (segment, "")
            };
            lines.push(OutputLine {
                at,
                channel: head.channel.as_deref().map(plain),
                text: plain(body),
                delimiter,
                gap: at == head.at
                    && (head.gap_before || previous_end.is_some_and(|last| last < at)),
            });
            at += segment.len() as u64;
        }
        previous_end = Some(next);
    }
    lines
}
