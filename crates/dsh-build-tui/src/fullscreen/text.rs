//! `PresentationModel` 的 text 相关方法（从 `fullscreen.rs` 的 `impl` 移出；子模块可直接访问私有字段）。

use super::*;

fn error_reader(node: &FullscreenNode) -> BlockViewer {
    let title = node.title.to_string();
    let body = if node.body.is_empty() {
        title.clone()
    } else {
        node.body.clone()
    };
    let mut source = super::reader::ReaderSource::detached(title, body);
    if missing_image(node.error_code.as_deref()) {
        source.kind = super::reader::ReaderTextKind::MissingImage;
    }
    let mut reader = BlockViewer::new(source);
    reader.node_id = node.id;
    reader
}

fn primary_text(node: &FullscreenNode) -> Option<&str> {
    let text = node
        .execution
        .as_deref()
        .and_then(|track| track.primary_copy.as_deref())
        .unwrap_or(&node.body);
    (!text.is_empty()).then_some(text)
}

impl PresentationModel {
    pub(crate) fn quote_target(&self) -> Option<&str> {
        if let Some(reader) = &self.viewer {
            return reader.focused_paragraph();
        }
        let node = self.source_node(self.selected_id?)?;
        if node.change.is_some() || !matches!(node.summary, SummaryDocument::Other) {
            return None;
        }
        let text = match node.kind {
            FullscreenNodeKind::Tool
            | FullscreenNodeKind::Shell
            | FullscreenNodeKind::JobOutput => node
                .execution
                .as_deref()
                .and_then(|t| t.primary_copy.as_deref())
                .unwrap_or(&node.body),
            FullscreenNodeKind::User
            | FullscreenNodeKind::Assistant
            | FullscreenNodeKind::Thinking
            | FullscreenNodeKind::Message
            | FullscreenNodeKind::Error => &node.body,
            _ => return None,
        };
        (!text.is_empty()).then_some(text)
    }

    /// Minimal's reader entry (Alt+R): open the latest READABLE content.
    ///
    /// Primary meaning is still 「the latest assistant reply」. When the latest
    /// turn ended in failure and nothing newer was produced, the failure detail
    /// is the latest readable content, so the same reader opens it (title = the
    /// specific cause, body = the provider detail). That gives Minimal the same
    /// raw-detail reading path Fullscreen has on its error row, through existing
    /// navigation rather than a new key or a layout switch.
    pub(crate) fn open_latest_message_reader(&mut self) {
        let assistant = self.nodes.iter().rev().find(|node| {
            node.kind == FullscreenNodeKind::Assistant
                && node.settled
                && !node.body.trim().is_empty()
        });
        let failure = self
            .nodes
            .iter()
            .rev()
            .find(|node| node.kind == FullscreenNodeKind::Error);
        let latest_is_failure = match (assistant, failure) {
            (Some(assistant), Some(failure)) => failure.id > assistant.id,
            (None, Some(_)) => true,
            _ => false,
        };
        if let Some(node) = failure.filter(|_| latest_is_failure) {
            let reader = error_reader(node);
            self.last_rail_hover = None;
            self.hover_preview = None;
            self.open_reader(reader);
            return;
        }
        if let Some(node) = assistant {
            self.selected_id = Some(node.id);
            self.open_viewer();
        }
    }

    pub(crate) fn open_latest_tool_reader(&mut self) -> bool {
        let Some(node) = self
            .nodes
            .iter()
            .rev()
            .find(|node| node.kind == FullscreenNodeKind::Tool)
        else {
            return false;
        };
        let source = super::reader::reader_source_for_node(
            node,
            &node.title,
            node.version,
            self.tz_offset_minutes,
            self.display_items
                .get("toolTiming")
                .copied()
                .unwrap_or(false),
            false,
        );
        let mut reader = BlockViewer::new(source);
        reader.node_id = node.id;
        self.open_reader(reader);
        true
    }

    pub(super) fn selected_error(&self) -> Option<&FullscreenNode> {
        self.selected_id
            .and_then(|id| self.source_node(id))
            .filter(|node| node.kind == FullscreenNodeKind::Error)
    }

    pub(crate) fn has_latest_turn_error(&self) -> bool {
        self.latest_turn_error().is_some()
    }

    pub(super) fn latest_turn_error(&self) -> Option<&FullscreenNode> {
        self.nodes
            .iter()
            .rev()
            .take_while(|node| node.kind != FullscreenNodeKind::User)
            .find(|node| node.kind == FullscreenNodeKind::Error)
    }

    pub(crate) fn open_selected_or_latest_error_reader(&mut self) -> bool {
        let selected = (self.focus == FullscreenFocus::Timeline)
            .then(|| self.selected_error())
            .flatten();
        let Some(reader) = selected
            .or_else(|| self.latest_turn_error())
            .map(error_reader)
        else {
            return false;
        };
        self.last_rail_hover = None;
        self.hover_preview = None;
        self.open_reader(reader);
        true
    }

    pub fn copy_text(&self) -> Option<String> {
        if self.viewer.is_some() {
            return self.viewer_copy_text();
        }
        if let Some(selected) = self.selected_id {
            if let Some(node) = self.source_node(selected) {
                match &node.summary {
                    SummaryDocument::Unavailable | SummaryDocument::Missing => return None,
                    SummaryDocument::Text(text) => return Some(text.clone()),
                    SummaryDocument::Other => {}
                }
                if let Some(changes::ChangeRow::File { source, .. }) = &node.change
                    && let Some(path) = source.delivery_path()
                {
                    return Some(path.to_owned());
                }
                if node.change.is_some() {
                    return Some(if node.collapsed || node.body.is_empty() {
                        node.title.to_string()
                    } else {
                        format!("{}\n{}", node.title, node.body)
                    });
                }
                if let Some(text) = primary_text(node) {
                    return Some(text.to_owned());
                }
            } else if let Some(&entry_idx) = self.entry_index.get(&selected)
                && self.entries[entry_idx].group_header
            {
                let bodies: Vec<_> = self.group_text(entry_idx).collect();
                if !bodies.is_empty() {
                    return Some(bodies.join("\n\n"));
                }
            }
        }
        self.last_assistant_body().map(str::to_owned)
    }

    fn last_assistant_body(&self) -> Option<&str> {
        self.nodes
            .iter()
            .rev()
            .find(|node| node.kind == FullscreenNodeKind::Assistant && !node.body.is_empty())
            .map(|node| node.body.as_str())
    }

    fn group_text(&self, entry_idx: usize) -> impl Iterator<Item = &str> {
        self.entries[entry_idx]
            .member_ids
            .iter()
            .flatten()
            .filter_map(|id| self.source_node(*id))
            .filter_map(primary_text)
    }

    // Ordinary timeline hints only. Changes and summaries have dedicated rows.
    pub(crate) fn can_copy_timeline(&self) -> bool {
        self.selected_id.is_some_and(|id| {
            self.source_node(id).and_then(primary_text).is_some()
                || self.entry_index.get(&id).is_some_and(|&idx| {
                    self.entries[idx].group_header && self.group_text(idx).next().is_some()
                })
        }) || self.last_assistant_body().is_some()
    }

    /// `y` copies the currently selected semantic block (whole block, never a
    /// viewport intersection).
    pub fn selected_reader_block_text(&self) -> Option<String> {
        self.viewer.as_ref()?.selected_block_text()
    }

    /// Live whole-document copy: refresh the reader source first so the copy
    /// reflects the latest presentation node even before the next frame.
    pub fn viewer_copy_text_live(&mut self) -> Option<String> {
        self.refresh_reader_source();
        self.viewer_copy_text()
    }

    /// `Y` copies the opened document's full source. The reader already keeps
    /// the exact source payload (primary copy for an execution node, body for
    /// ordinary text); this never reconstructs bytes from wrapped cells.
    pub fn viewer_copy_text(&self) -> Option<String> {
        self.viewer.as_ref()?.full_document_text()
    }

    /// `/copy` intentionally ignores selection/viewer and targets the latest
    /// Assistant reply only.
    pub fn latest_assistant_text(&self) -> Option<String> {
        self.nodes
            .iter()
            .rev()
            .find(|node| node.kind == FullscreenNodeKind::Assistant && !node.body.is_empty())
            .map(|node| node.body.clone())
    }

    /// （`/copy <N>`）：第 `number` 回合的全文 —— 锚表定位
    /// 回合边界，拼接组头之后、下一组头之前全部非空 body（用户消息 +
    /// Assistant + 思考 + 工具正文；标记/隐藏节点 body 恒空，天然不参与）。
    /// 只读投影：Session Log 仍是唯一事实源。
    pub fn turn_text(&self, number: u64) -> Option<String> {
        let idx = self
            .turn_starts
            .iter()
            .position(|anchor| anchor.number == number)?;
        let anchor = self.turn_starts[idx];
        let bound = self.turn_starts.get(idx + 1).map(|a| a.node_id);
        let parts: Vec<&str> = self
            .nodes
            .iter()
            .filter(|node| {
                node.id > anchor.node_id
                    && bound.is_none_or(|b| node.id < b)
                    && !node.body.is_empty()
            })
            .map(|node| node.body.as_str())
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }

    /// 选中块的元数据复制文本 —— 标题 + 完整时间戳
    /// （Viewer 同款 YYYY-MM-DD HH:MM:SS）+ 空行 + 内容。无选区或选中块
    /// 无内容 → None（调用方给中性提示）。同样只是投影，不改写日志。
    /// 零输出工具调用仍以完整标题（真实命令）为内容，保证至少一个既有
    /// 交互入口能复制到完整命令字节。
    pub fn block_metadata_text(&self, tz_offset_minutes: i64) -> Option<String> {
        let node = self.selected_id.and_then(|id| self.source_node(id))?;
        let body = match &node.summary {
            SummaryDocument::Unavailable | SummaryDocument::Missing => return None,
            SummaryDocument::Text(text) => text,
            SummaryDocument::Other => &node.body,
        };
        let title_only_tool =
            body.is_empty() && node.kind == FullscreenNodeKind::Tool && !node.title.is_empty();
        if body.is_empty() && !title_only_tool {
            return None;
        }
        let mut out = String::new();
        out.push_str(node.title.as_ref());
        out.push('\n');
        if let Some(ts) = crate::tui::format_ts_full(node.time, tz_offset_minutes) {
            out.push_str(&ts);
            out.push('\n');
        }
        out.push('\n');
        out.push_str(body);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_drag_quotes_only_the_selected_message_fragment() {
        let mut model = PresentationModel::new();
        model.apply(&PresentationEvent::new(
            8,
            "assistant_message",
            serde_json::json!({"content": "IMAGE_OK"}),
        ));
        model.set_timeline_rect(Some(Rect::new(0, 0, 80, 20)));
        let view = model.viewport(80, 20);
        let (row, col) = view
            .rows
            .iter()
            .enumerate()
            .find_map(|(row, line)| {
                let text = line.to_string();
                text.find("IMAGE_OK")
                    .map(|byte| (row, unicode_width::UnicodeWidthStr::width(&text[..byte])))
            })
            .unwrap();
        let mouse = |kind, col| MouseEvent {
            kind,
            column: col as u16,
            row: row as u16,
            modifiers: KeyModifiers::NONE,
        };
        let mut gesture = super::super::gesture::Gesture::default();
        assert!(gesture.mouse(
            &mut model,
            mouse(MouseEventKind::Down(MouseButton::Left), col)
        ));
        assert_eq!(model.quote_target(), Some("IMAGE_OK"));
        model.viewport(80, 20);
        assert!(gesture.mouse(
            &mut model,
            mouse(MouseEventKind::Drag(MouseButton::Left), col + 4)
        ));
        gesture.mouse(
            &mut model,
            mouse(MouseEventKind::Up(MouseButton::Left), col + 4),
        );
        let excerpt = gesture.copied.unwrap();
        assert_eq!(&*excerpt.text, "IMAGE");
        assert_eq!(excerpt.source.unwrap().seq, 8);
        assert_eq!(model.quote_target(), Some("IMAGE_OK"));
    }
}
