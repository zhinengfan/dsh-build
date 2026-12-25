use super::*;
use ratatui::style::Style;

#[derive(Debug)]
pub struct Bar {
    pub(super) selection: u64,
    pub area: Rect,
    pub label: String,
    actions: Vec<(Range<u16>, Action)>,
}

impl ActiveEnd {
    pub(super) fn row(self, layout: &Layout, span: &TextSpan) -> Option<u16> {
        let mut visible = layout.project(span);
        match self {
            Self::Start => visible.next(),
            Self::End => visible.last(),
        }
        .map(|run| run.row)
    }
}

impl Bar {
    pub fn hit(&self, p: Position) -> Option<Action> {
        if !self.area.contains(p) {
            return None;
        }
        self.actions
            .iter()
            .find(|(range, _)| range.contains(&(p.x - self.area.x)))
            .map(|(_, action)| *action)
    }

    pub fn draw(&self, buffer: &mut Buffer) {
        let style = Style::reset().add_modifier(Modifier::REVERSED | Modifier::BOLD);
        buffer.set_stringn(
            self.area.x,
            self.area.y,
            &self.label,
            self.area.width as usize,
            style,
        );
    }

    pub(super) fn layout(
        frame: &ReadFrame,
        span: &TextSpan,
        anchor: &ReleaseAnchor,
        status: Status,
        selection: u64,
    ) -> Option<Self> {
        let area = frame.area;
        let row = anchor.active.row(frame.layout, span)?;
        // Preserve the gap when Up landed on whitespace and the endpoint snapped to text.
        let y = (i32::from(anchor.up.y) + i32::from(row) - i32::from(anchor.row))
            .clamp(i32::from(area.y), i32::from(area.bottom() - 1)) as u16;
        let mut bar = Self::label(frame, status, selection, area.width)?;
        let w = bar.area.width;
        for y in [y.checked_add(1), y.checked_sub(1)].into_iter().flatten() {
            if !(area.y..area.bottom()).contains(&y) {
                continue;
            }
            let mut left = 0;
            let pointer = anchor.up.x.saturating_sub(area.x);
            let mut best = None;
            let occupied = frame
                .layout
                .project(span)
                .filter(|run| run.row == y - area.y && run.cells.start < area.width)
                .map(|run| run.cells.clone())
                .chain(std::iter::once(area.width..area.width));
            for cells in occupied {
                if cells.start.saturating_sub(left) >= w {
                    let x = pointer.clamp(left, cells.start - w);
                    if best.is_none_or(|old| pointer.abs_diff(x) < pointer.abs_diff(old)) {
                        best = Some(x);
                    }
                }
                left = left.max(cells.end);
            }
            if let Some(x) = best {
                bar.area = Rect::new(area.x + x, y, w, 1);
                return Some(bar);
            }
        }
        let target = frame
            .status_row
            .filter(|r| !r.is_empty() && !r.intersects(area))?;
        if w > target.width {
            bar = Self::label(frame, status, selection, target.width)?;
        }
        bar.area.x = anchor.up.x.clamp(target.x, target.right() - bar.area.width);
        bar.area.y = target.y;
        Some(bar)
    }

    fn label(frame: &ReadFrame, status: Status, selection: u64, columns: u16) -> Option<Self> {
        let width = usize::from(columns);
        let shell = frame.view.surface == Surface::Shell;
        let quote = frame.can_quote && !shell;
        let manual = status == Status::Selected;
        let english = crate::i18n::locale() == crate::i18n::Locale::En;
        let copy = match (manual, english) {
            (true, true) => "Copy",
            (true, false) => "复制",
            (false, _) => "重试",
        };
        let retry_key = frame.can_retry_key && !shell;
        let message = match status {
            Status::Selected if english => "Selected",
            Status::Selected => "已选中",
            Status::Pending => "复制中",
            Status::Clipboard => "✓ 已复制",
            Status::Sent => "已发送至终端",
            Status::Failed => "复制失败",
        };
        let mut label = String::new();
        let mut actions = Vec::new();
        for (description, retry, reference, separator) in [
            (
                message,
                if retry_key {
                    if manual && english {
                        "y Copy"
                    } else if manual {
                        "y 复制"
                    } else {
                        "y 重试"
                    }
                } else {
                    copy
                },
                if frame.view.surface == Surface::Transcript {
                    "引用给打开者 Alt+R"
                } else {
                    "引用 Alt+R"
                },
                " │ ",
            ),
            (message, copy, "引用", " │ "),
            ("", copy, "引用", " "),
            ("", copy, "引用", ""),
            ("", if manual { copy } else { "↻" }, "引", ""),
            ("", if manual { copy } else { "↻" }, "", ""),
        ] {
            label.clear();
            actions.clear();
            label.push_str(description);
            for (enabled, caption, action) in [
                (manual || status == Status::Failed, retry, Action::Retry),
                (quote, reference, Action::Quote),
            ] {
                if !enabled || caption.is_empty() {
                    continue;
                }
                if !label.is_empty() {
                    label.push_str(if action == Action::Retry {
                        " · "
                    } else {
                        separator
                    });
                }
                let start = label.width() as u16;
                label.push_str(caption);
                actions.push((start..label.width() as u16, action));
            }
            if !label.is_empty() && label.width() <= width {
                break;
            }
        }
        if label.is_empty() || label.width() > width {
            label = crate::selection::truncate(message, width);
            actions.clear();
        }
        let w = label.width() as u16;
        if w == 0 || w > columns {
            return None;
        }
        Some(Self {
            selection,
            area: Rect::new(0, 0, w, 1),
            label,
            actions,
        })
    }
}
