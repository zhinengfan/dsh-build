//! Background commands live in the same workspace even on a jobs-only host.

use super::*;
use crate::{
    fullscreen::ScreenMode,
    render::sheet::paint_scroll_thumb,
    selection::{display_width, shorten_middle, truncate},
    work_surfaces::{JobChunkDto, JobDetailOutput, JobScope, format_duration_ms, output},
};
use ratatui::widgets::Paragraph;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug)]
pub(super) struct JobReader {
    id: String,
    row_key: String,
    request: String,
    next: u64,
    earliest: u64,
    chunks: Vec<JobChunkDto>,
    page: Option<OutputPage>,
    received: bool,
    lossy: bool,
    failed: bool,
}

/// Store plain text and wrap coordinates, never a styled terminal row per
/// retained line. Repainting a clock or scrolling visits just the visible rows.
#[derive(Debug)]
struct OutputPage {
    width: usize,
    text: String,
    rows: Vec<OutputRow>,
}

#[derive(Debug)]
enum OutputRow {
    Gap,
    Text {
        at: Option<u64>,
        bytes: std::ops::Range<usize>,
    },
}

impl OutputPage {
    fn new(chunks: &[JobChunkDto], earliest: u64, width: usize) -> Self {
        let mut text = String::new();
        let mut rows = Vec::new();
        for line in output::lines(chunks) {
            if line.gap {
                if earliest == 0 || line.at != earliest {
                    rows.push(OutputRow::Gap);
                }
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
            }
            let gutter = line.at.checked_ilog10().unwrap_or(0) as usize + 3;
            for (index, segment) in line.text.split('\n').enumerate() {
                if index > 0 {
                    text.push('\n');
                }
                let base = text.len();
                let mut start = base;
                text.push_str(segment);
                let mut at = (index == 0 && gutter < width).then_some(line.at);
                let mut used = if at.is_some() { gutter } else { 0 };
                if used + display_width(segment) > width || segment.contains('\t') {
                    for (pos, cluster) in segment.grapheme_indices(true) {
                        let cells = if cluster == "\t" {
                            4
                        } else {
                            display_width(cluster)
                        };
                        if used > 0 && used + cells > width {
                            let end = base + pos;
                            rows.push(OutputRow::Text {
                                at: at.take(),
                                bytes: start..end,
                            });
                            start = end;
                            used = 0;
                        }
                        used += cells;
                    }
                }
                rows.push(OutputRow::Text {
                    at,
                    bytes: start..text.len(),
                });
            }
            text.push_str(line.delimiter);
        }
        Self { width, text, rows }
    }

    fn render(&self, row: &OutputRow) -> Line<'static> {
        let OutputRow::Text { at, bytes } = row else {
            return Line::styled(tr(k::JOB_OUTPUT_GAP), theme::warning());
        };
        let mut spans = Vec::new();
        if let Some(at) = at {
            spans.push(Span::styled(format!("{at}| "), theme::panel_caption()));
        }
        spans.push(Span::styled(
            self.text[bytes.clone()].replace('\t', "    "),
            theme::primary_text(),
        ));
        Line::from(spans)
    }
}

impl JobReader {
    pub(super) fn can_copy(&self) -> bool {
        self.page
            .as_ref()
            .map_or(!self.chunks.is_empty(), |page| !page.text.is_empty())
    }

    fn page(&mut self, width: usize) -> &OutputPage {
        if self.page.as_ref().is_some_and(|page| page.width != width) {
            self.page = None;
        }
        self.page
            .get_or_insert_with(|| OutputPage::new(&self.chunks, self.earliest, width))
    }

    fn copy(&self) -> String {
        // A key can arrive after a batch but before its first paint.
        match &self.page {
            Some(page) => page.text.clone(),
            None => OutputPage::new(&self.chunks, self.earliest, usize::MAX).text,
        }
    }
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
        * 1000.0
}

fn one_line(text: &str) -> String {
    crate::render::tool::single_line(&output::plain(text))
}

fn elapsed(job: &JobSnapshot, start: Option<f64>, now: f64) -> Option<String> {
    let start = start?;
    let end = job.finished_at.or_else(|| {
        (job.scope == JobScope::Current && matches!(job.status.as_str(), "running" | "stopping"))
            .then_some(now)
    })?;
    (end >= start).then(|| format_duration_ms((end - start) as i64))
}

fn status(job: &JobSnapshot) -> String {
    match job.status.as_str() {
        "running" | "stopping" if job.stop_requested_at.is_some() => {
            label("Stop requested", "已请求中断")
        }
        "running" => tr(k::JOB_STATUS_RUNNING),
        "stopping" => tr(k::JOB_STATUS_STOPPING),
        "completed" => tr(k::JOB_STATUS_COMPLETED),
        "failed" => tr(k::JOB_STATUS_FAILED),
        "killed" => tr(k::JOB_STATUS_KILLED),
        "unknown" => label("Unknown", "未知"),
        other => return one_line(other),
    }
    .into()
}

fn scope(scope: JobScope) -> &'static str {
    match scope {
        JobScope::Current => label("Current", "当前"),
        JobScope::Record => label("Record", "已有记录"),
        JobScope::Unowned => label("Unowned", "未归属"),
        JobScope::Copied => label("Copied", "历史复制"),
    }
}

impl TeamPanel {
    pub(super) fn open_job_reader(&self) -> Option<JobReader> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let Row::Job(job) = self.detail_row()? else {
            return None;
        };
        let output = job.output.as_ref()?;
        match job.scope {
            JobScope::Current | JobScope::Record
                if job.owner.as_ref() == Some(&self.board.work.session_id) => {}
            JobScope::Unowned if job.owner.is_none() => {}
            _ => return None,
        }
        Some(JobReader {
            id: job.id.clone(),
            row_key: job.row_key.clone()?,
            request: NEXT.fetch_add(1, Ordering::Relaxed).to_string(),
            next: 0,
            earliest: output.earliest,
            chunks: Vec::new(),
            page: None,
            received: false,
            failed: false,
            lossy: false,
        })
    }

    pub(in crate::tui::team) fn job_reader(&self) -> Option<(&str, &str, &str)> {
        let reader = self.reader.as_ref()?;
        self.open
            .then_some((&reader.id, &reader.row_key, &reader.request))
    }

    fn owned_job(&self) -> Option<(&str, &str)> {
        let Row::Job(job) = self.active_row()? else {
            return None;
        };
        (job.owner.as_ref() == Some(&self.board.work.session_id))
            .then_some((&job.id, job.row_key.as_deref()?))
    }

    pub(in crate::tui::team) fn apply_job_error(&mut self, payload: &serde_json::Value) -> bool {
        let Some((id, key)) = self.owned_job() else {
            return false;
        };
        if !self.open
            || payload["sessionId"] != self.board.work.session_id
            || payload["generation"] != self.board.work.generation
            || payload["jobId"] != id
            || payload["rowKey"] != key
        {
            return false;
        }
        let Some(message) = payload["message"].as_str() else {
            return false;
        };
        self.job_error = Some((key.to_owned(), one_line(message)));
        true
    }

    fn job_error(&self) -> Option<&str> {
        let (key, message) = self.job_error.as_ref()?;
        (self.owned_job()?.1 == key).then_some(message)
    }

    pub(crate) fn apply_job_output(&mut self, payload: &serde_json::Value) -> bool {
        let Some(reader) = self.reader.as_mut().filter(|_| self.open) else {
            return false;
        };
        let Ok(batch) = JobDetailOutput::deserialize(payload) else {
            return false;
        };
        if batch.session_id != self.board.work.session_id
            || batch.generation != self.board.work.generation
            || batch.job_id != reader.id
            || batch.row_key != reader.row_key
            || batch.request_id != reader.request
            || batch.to_total < reader.next
            || batch.from_total > batch.to_total
        {
            return false;
        }
        reader.failed = batch.failed;
        if !batch.failed {
            reader.received = true;
            reader.page = None;
            reader.lossy |= batch.lossy || batch.from_total > reader.next;
            reader.next = batch.to_total;
            reader.earliest = reader.earliest.max(batch.earliest);
            output::merge(&mut reader.chunks, batch.chunks);
            output::retain_from(&mut reader.chunks, reader.earliest);
        }
        true
    }

    pub(super) fn copy_job_output(&self) -> Navigation {
        let Some(reader) = &self.reader else {
            return Navigation::Stay;
        };
        let text = reader.copy();
        if text.is_empty() {
            return Navigation::Stay;
        }
        Navigation::Send(self.stamp(TuiAction::copy_scoped(
            text,
            label("Job output", "后台输出"),
        )))
    }

    pub(super) fn job_details(&self, job: &JobSnapshot, width: u16) -> String {
        let key_width = if width < 56 { 10 } else { 14 };
        let mut lines = Vec::new();
        let mut field = |key: &str, value: &str| {
            lines.push(format!(
                "{}{}",
                selection::pad_cell(key, key_width),
                output::plain(value)
            ));
        };
        if let Some(description) = job.description.as_deref().filter(|s| !s.is_empty()) {
            field(label("Summary", "描述"), description);
        }
        let command = matches!(job.kind.as_str(), "bash" | "pwsh");
        field(
            if command {
                label("Command", "命令")
            } else {
                label("Label", "名称")
            },
            &job.label,
        );
        let mut source = vec![scope(job.scope)];
        match job.origin.as_deref() {
            Some("ptc") => source.push("PTC"),
            Some("tool") => source.push(label("Tool", "工具")),
            _ => {}
        }
        if job.scope == JobScope::Copied
            && let Some(owner) = &job.owner
        {
            source.push(owner);
        }
        field(
            label("Status", "状态"),
            &format!("{} · {}", status(job), source.join(" · ")),
        );
        if let Some(progress) = &job.progress {
            field(label("Progress", "进度"), progress);
        }
        let now = now_ms();
        if let Some(total) = elapsed(job, job.started_at, now) {
            field(label("Elapsed", "总耗时"), &total);
        }
        if let Some(wait) = elapsed(job, job.stop_requested_at, now) {
            field(label("Stop wait", "中断等待"), &wait);
        }
        if let Some(code) = job.exit_code {
            field(label("Exit code", "退出码"), &code.to_string());
        }
        if let Some(detail) = job.detail.as_deref().filter(|s| !s.trim().is_empty()) {
            field(label("Detail", "详情"), detail);
        }
        field("ID", &one_line(&job.id));
        lines.join("\n")
    }

    fn job_keys(&self, width: usize, tiny: bool) -> String {
        if tiny && !self.detail && self.commands().enter.is_some() && width >= 38 {
            return label(
                "Tab Next Enter Details ? Help Esc Close",
                "Tab 切换  Enter 详情  ? 帮助  Esc 关闭",
            )
            .into();
        }
        let narrow = width < 52;
        let mut keys = Vec::new();
        let stop = matches!(self.commands().interrupt, Some(Target::Job(_)));
        if self.detail {
            if stop && !narrow {
                keys.push(label("Ctrl+X Request stop", "Ctrl+X 请求中断"));
            }
            if self.reader.as_ref().is_some_and(JobReader::can_copy) {
                keys.push(if narrow {
                    label("y Copy", "y 复制")
                } else {
                    label("y Copy output", "y 复制输出")
                });
            }
        } else {
            if self.commands().enter.is_some() {
                keys.push(if narrow {
                    label("Enter View", "Enter 详")
                } else {
                    label("Enter Details", "Enter 详情")
                });
            }
            if stop && !narrow {
                keys.push(label("Ctrl+X Stop by ID", "Ctrl+X 按 ID 中断"));
            }
            if !narrow {
                keys.push(label("? Help", "? 帮助"));
            }
        }
        if self.detail || narrow {
            keys.push(if narrow {
                label("Esc Back", "Esc 返")
            } else {
                label("Esc Back", "Esc 返回")
            });
        }
        let footer = keys.join("    ");
        if display_width(&footer) <= width {
            footer
        } else {
            keys.pop().unwrap_or_default().into()
        }
    }

    pub(crate) fn render_jobs(
        &self,
        frame: &mut crate::terminal::Frame<'_>,
        area: Rect,
        mode: ScreenMode,
        viewport: &mut crate::list_input::ListViewport,
        shell: bool,
    ) -> Option<SheetFrameLayout> {
        if self.tab != Tab::Jobs {
            return None;
        }
        let mut layout = SheetFrameLayout::page(area, mode);
        let width = usize::from(layout.body.width);
        if width < 2 || layout.body.is_empty() {
            return Some(layout);
        }
        let count = self.background_counts().1;
        let title = format!("Team · {} ({count})", label("Commands", "后台命令"));
        layout.paint_page(
            frame,
            &title,
            if shell {
                "/shell"
            } else {
                label("Same snapshot", "同源快照")
            },
            &self.job_keys(width, area.height <= 8),
            false,
        );
        if layout.body.height >= 5 {
            let tabs = layout.take_top(1);
            let mut x = tabs.x;
            let small = width < 48;
            for (i, (text, n)) in [
                (
                    if small {
                        label("Team", "成员")
                    } else {
                        label("Members", "成员")
                    },
                    self.board.member_count(),
                ),
                (label("Tasks", "任务"), self.board.team.tasks.len()),
                (
                    if small {
                        label("Jobs", "后台")
                    } else {
                        label("Commands", "后台")
                    },
                    count,
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let text = if i == 2 {
                    format!("[{text}({n})]")
                } else {
                    format!(" {text}({n}) ")
                };
                let w = (display_width(&text) as u16).min(tabs.right().saturating_sub(x));
                let hit = Rect::new(x.min(tabs.right()), tabs.y, w, 1);
                let style = if i == 2 {
                    theme::focus()
                        .add_modifier(Modifier::BOLD)
                        .remove_modifier(Modifier::REVERSED)
                } else {
                    theme::panel_caption()
                };
                frame.render_widget(Line::styled(truncate(&text, w as usize), style), hit);
                layout.tabs.push(hit);
                x += w + 1;
            }
            let rule = if crate::terminal_env::TerminalEnv::current().unicode {
                "─"
            } else {
                "-"
            };
            frame.render_widget(
                Line::styled(rule.repeat(width), theme::panel_border()),
                layout.take_top(1),
            );
        }
        if let Some(hint) = self
            .job_error()
            .or_else(|| self.hint_text())
            .filter(|_| layout.body.height > 1)
        {
            frame.render_widget(
                Line::styled(truncate(&one_line(hint), width), theme::warning()),
                layout.reserve_body_tail(1, 0),
            );
        }
        let jobs = &self.board.work.jobs;
        layout.set_row_count(jobs.len());
        if jobs.is_empty() {
            frame.render_widget(
                Line::styled(self.empty_message(), theme::muted()),
                layout.body,
            );
            viewport.track(0..0);
            return Some(layout);
        }
        let target = if viewport.following() {
            self.selection
        } else {
            viewport.anchor()
        }
        .min(jobs.len() - 1);
        let (window, _) = crate::render::frame::settle_picker_window(
            &vec![1; jobs.len()],
            viewport.anchor_mut(),
            target,
            usize::from(layout.body.height),
        );
        viewport.track(window.clone());
        let now = now_ms();
        let statuses: Vec<_> = jobs[window.clone()]
            .iter()
            .map(|job| {
                if job.status == "running"
                    && job.stop_requested_at.is_none()
                    && let Some(duration) = elapsed(job, job.started_at, now)
                {
                    return format!("{} {duration}", label("Run", "运行"));
                }
                status(job)
            })
            .collect();
        let status_width = statuses
            .iter()
            .map(|s| display_width(s))
            .max()
            .unwrap_or(0)
            .min(width / 3);
        for ((i, &rect), right) in window.clone().zip(&layout.row_rects).zip(statuses) {
            let job = &jobs[i];
            let active = !self.selection_stale && self.selection == i;
            let tag = if job.scope == JobScope::Current {
                String::new()
            } else {
                format!("{}  ", scope(job.scope))
            };
            let available = width
                .saturating_sub(selection::MARKER_GUTTER + status_width + display_width(&tag) + 1);
            let title = one_line(job.title());
            let reserved = (available / 2).min(if width < 52 { 10 } else { 20 });
            let id_width = available
                .saturating_sub(display_width(&title) + 2)
                .max(reserved);
            let id = shorten_middle(&one_line(&job.id), id_width);
            let title = truncate(&title, available.saturating_sub(display_width(&id) + 2));
            let pad = available.saturating_sub(display_width(&title) + display_width(&id) + 2) + 1;
            let mut line = selection::page_row(
                vec![
                    Span::styled(title, theme::primary_text()),
                    Span::styled(format!("  {id}"), theme::panel_caption()),
                    Span::raw(" ".repeat(pad)),
                    Span::styled(tag, theme::muted()),
                    Span::styled(
                        selection::right_cell(&right, status_width),
                        theme::primary_text(),
                    ),
                ],
                width,
                active,
                false,
            );
            for span in &mut line.spans {
                span.style = span.style.remove_modifier(Modifier::REVERSED);
            }
            frame.render_widget(line, rect);
        }
        paint_scroll_thumb(frame, layout.scrollbar, window, jobs.len());
        Some(layout)
    }

    pub(crate) fn render_job_detail(
        &mut self,
        frame: &mut crate::terminal::Frame<'_>,
        area: Rect,
        mode: ScreenMode,
        detail: &str,
    ) -> Option<SheetFrameLayout> {
        let Row::Job(job) = self.detail_row()? else {
            return None;
        };
        let mut layout = SheetFrameLayout::page(area, mode);
        let width = usize::from(layout.body.width);
        if width < 2 || layout.body.is_empty() {
            return Some(layout);
        }
        let state = status(job);
        let title_room = width.saturating_sub(display_width(&state) + 4);
        let id = shorten_middle(&one_line(&job.id), (title_room / 2).min(24));
        let title = truncate(
            &one_line(job.title()),
            title_room.saturating_sub(display_width(&id) + 3),
        );
        layout.paint_page(
            frame,
            &format!("{title} · {id}"),
            &state,
            &self.job_keys(width, area.height <= 8),
            false,
        );

        if let Some(message) = self.job_error() {
            frame.render_widget(
                Line::styled(truncate(message, width), theme::warning()),
                layout.reserve_body_tail(1, 0),
            );
        }
        let mut lines = Vec::new();
        let mut add = |line: Line<'static>| {
            if line.width() <= width {
                lines.push(line);
                return;
            }
            let pieces = crate::tui::wrap_line(&line, width);
            if pieces.is_empty() {
                lines.push(Line::default());
            } else {
                lines.extend(pieces);
            }
        };
        for text in detail.split('\n') {
            add(Line::styled(
                text.replace('\t', "    "),
                theme::primary_text(),
            ));
        }
        if let Some(reader) = &self.reader {
            let rule = if crate::terminal_env::TerminalEnv::current().unicode {
                "─"
            } else {
                "-"
            };
            add(Line::styled(rule.repeat(width), theme::panel_border()));
            let heading = label("Currently retained output", "当前保留输出");
            let coords = if reader.received {
                format!(
                    "{}..{} {}",
                    reader.earliest,
                    reader.next,
                    label("bytes", "字节")
                )
            } else {
                label("Reading…", "读取中…").into()
            };
            add(Line::styled(
                format!("{heading} · {coords}"),
                theme::panel_heading(),
            ));
            if reader.failed {
                add(Line::styled(
                    label("Read failed · reopen to retry", "读取失败 · 重新打开可重试"),
                    theme::warning(),
                ));
            }
            if reader.earliest > 0 {
                let n = reader.earliest;
                let message = if crate::i18n::locale() == crate::i18n::Locale::Zh {
                    format!("! 前序 {n} 字节已被环形缓冲覆盖")
                } else {
                    format!("! First {n} bytes evicted by the ring")
                };
                add(Line::styled(message, theme::warning()));
            } else if reader.lossy {
                add(Line::styled(tr(k::JOB_OUTPUT_LOSSY), theme::warning()));
            }
        }
        let height = usize::from(layout.body.height).max(1);
        let page = self.reader.as_mut().map(|reader| reader.page(width));
        let count = lines.len() + page.map_or(0, |p| p.rows.len());
        let start = self.detail_scroll.min(count.saturating_sub(height));
        let range = start..(start + height).min(count);
        let offset = start.saturating_sub(lines.len());
        let mut visible: Vec<_> = lines.into_iter().skip(start).take(height).collect();
        if let Some(page) = page {
            visible.extend(
                page.rows
                    .iter()
                    .skip(offset)
                    .take(height - visible.len())
                    .map(|row| page.render(row)),
            );
        }
        self.set_detail_metrics(count.saturating_sub(height), height);
        frame.render_widget(Paragraph::new(visible), layout.body);
        layout.set_row_count(count);
        paint_scroll_thumb(frame, layout.scrollbar, range, count);
        Some(layout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carriage_returns_are_scrollable_rows_without_invented_offsets() {
        let chunks = [JobChunkDto {
            at: 0,
            text: "0%\r30%\r\r100%\r\ndone".into(),
            channel: None,
            gap_before: false,
        }];
        let page = OutputPage::new(&chunks, 0, 12);
        let rows = page
            .rows
            .iter()
            .map(|row| page.render(row).to_string())
            .collect::<Vec<_>>();
        assert_eq!(rows, ["0| 0%", "30%", "", "100%", "14| done"]);
        assert_eq!(page.text, "0%\n30%\n\n100%\r\ndone");
        let narrow = OutputPage::new(&chunks, 0, 3);
        assert_eq!(narrow.text, page.text);
        assert_eq!(narrow.rows.len(), 7);
    }
}
