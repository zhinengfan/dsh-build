//! Copy, session transcript, and diagnostic output.

use super::*;
use crate::tui::diagnostics::{DoctorEntry, Tone};

impl TimelineModel {
    /// `/copy` + `/copy <N>`：把控制请求折成精确文本
    /// 的 copy action（携带范围标签，宿主回显「已复制 · <范围>」）。目标
    /// 不存在时给中性提示（第 N 回合不存在 / 无 Assistant 回复）。
    pub fn take_copy_request_action(&mut self) -> Option<TuiAction> {
        let request = self.copy_request.take()?;
        match request {
            CopyRequest::LatestAssistant => self
                .presentation
                .latest_assistant_text()
                .map(TuiAction::copy)
                .or_else(|| {
                    self.command_hint = Some(CommandHint::new(
                        tr(k::COPY_NO_ASSISTANT),
                        HintOutcome::Neutral,
                    ));
                    None
                }),
            CopyRequest::Turn(number) => {
                let text = self.presentation.turn_text(number);
                if text.is_none() {
                    self.command_hint = Some(CommandHint::new(
                        tw!(k::COPY_NO_TURN, "n" => number),
                        HintOutcome::Neutral,
                    ));
                    return None;
                }
                let scope = tw!(k::COPY_SCOPE_TURN, "n" => number);
                Some(TuiAction::copy_scoped(text.unwrap_or_default(), scope))
            }
        }
    }

    /// Timeline 选中块的元数据复制（`c`）—— 标题 +
    /// 完整时间戳 + 内容。无选区/无内容 → 中性提示。
    pub fn copy_selected_block_metadata(&mut self) -> Option<TuiAction> {
        let tz = self.presentation.tz_offset_minutes();
        let text = self.presentation.block_metadata_text(tz);
        match text {
            Some(text) => {
                let scope = tr(k::COPY_SCOPE_BLOCK).to_string();
                Some(TuiAction::copy_scoped(text, scope))
            }
            None => {
                self.show_copy_result(CommandHint::new(tr(k::COPY_NONE), HintOutcome::Warning));
                None
            }
        }
    }

    /// Reader `y`: copy the currently selected semantic block. Whole block,
    /// source-backed, no viewport intersection arithmetic.
    pub fn copy_viewer_selected_block(&mut self) -> Option<TuiAction> {
        self.presentation.refresh_reader();
        let text = self.presentation.selected_reader_block_text();
        match text {
            Some(text) => {
                let scope = tr(k::COPY_SCOPE_READER_BLOCK).to_string();
                Some(TuiAction::copy_scoped(text, scope))
            }
            None => {
                self.show_copy_result(CommandHint::new(tr(k::COPY_NONE), HintOutcome::Warning));
                None
            }
        }
    }

    /// Reader `Y`: copy the opened document's full source, clearly distinct
    /// from the selected-block scope of `y`.
    pub fn copy_viewer_whole_block(&mut self) -> Option<TuiAction> {
        let text = self.presentation.viewer_copy_text_live();
        match text {
            Some(text) => {
                let scope = tr(k::COPY_SCOPE_READER_FULL).to_string();
                Some(TuiAction::copy_scoped(text, scope))
            }
            None => {
                self.show_copy_result(CommandHint::new(tr(k::COPY_NONE), HintOutcome::Warning));
                None
            }
        }
    }

    /// 消费 `/transcript` 转写请求（帧管线内一次性消费）。
    pub fn take_transcript_request(&mut self) -> bool {
        std::mem::take(&mut self.transcript_pending)
    }

    pub(crate) fn terminal_entries(&self) -> Vec<DoctorEntry> {
        use Tone::{Muted, Ok, Warn};
        let env = &self.terminal_env;
        let supported = |enabled| {
            if enabled {
                tr(k::DOCTOR_YES)
            } else {
                tr(k::DOCTOR_NO)
            }
        };
        let (notify, tone) = if !self.notifications_enabled() {
            (format!("OSC 9/BEL {}", tr(k::DOCTOR_OFF)), Muted)
        } else if self.orca_hooks_active() {
            (tr(k::DOCTOR_ORCA_NOTIFY).into(), Ok)
        } else {
            (format!("OSC 9/BEL {}", tr(k::DOCTOR_ON)), Ok)
        };
        let mut rows = Vec::new();
        let mut add = |key, summary, tone| rows.push(DoctorEntry::new(tr(key), summary, tone));
        add(
            k::DOCTOR_FAMILY,
            if env.orca {
                format!("Orca PTY · {}", env.family.label())
            } else {
                env.family.label().into()
            },
            Muted,
        );
        add(
            k::DOCTOR_KITTY,
            supported(env.kitty_graphics).into(),
            if env.kitty_graphics { Ok } else { Muted },
        );
        add(k::DOCTOR_NOTIFY, notify, tone);
        add(k::DOCTOR_COLOR, color_level_label(), Muted);
        add(
            k::DOCTOR_UNICODE,
            supported(env.unicode).into(),
            if env.unicode { Ok } else { Warn },
        );
        add(
            k::DOCTOR_ALT_SCREEN,
            tr(if env.inline_capable {
                k::DOCTOR_AVAILABLE
            } else {
                k::DOCTOR_UNAVAILABLE
            })
            .into(),
            if env.inline_capable { Ok } else { Warn },
        );
        add(
            k::DOCTOR_CURSOR,
            if env.cursor_shape {
                "DECSCUSR (bar)".into()
            } else {
                tr(k::DOCTOR_NO).into()
            },
            if env.cursor_shape { Ok } else { Muted },
        );
        add(k::DOCTOR_CLIPBOARD, clipboard_backend_label(), Muted);
        match env.multiplexer {
            crate::terminal_env::Multiplexer::None => {
                add(k::DOCTOR_MULTIPLEXER, "none".into(), Muted)
            }
            other => add(
                k::DOCTOR_MULTIPLEXER,
                format!(
                    "{} — {}",
                    other.label(),
                    tw!(k::TERMINAL_MULTIPLEXER, "name" => other.label())
                ),
                Warn,
            ),
        }
        add(k::DOCTOR_QUIT_KEY, env.quit_key_label().into(), Muted);
        rows
    }

    pub fn doctor_report_lines(&self, width: usize) -> Vec<Line<'static>> {
        let p = crate::theme::palette();
        let dim = crate::theme::muted();
        let head = Style::default().fg(p.accent_system);
        let label =
            |name: &str, value: String| Line::from(Span::styled(format!("  {name}: {value}"), dim));
        let mut lines = vec![Line::from(Span::styled(tr(k::DOCTOR_TITLE), head))];
        let width = width.max(20);
        if !self.doctor_attention.is_empty() {
            lines.push(Line::from(Span::styled(tr(k::DOCTOR_ATTENTION), head)));
            for (key, value) in &self.doctor_attention {
                lines.push(label(key, value.clone()));
            }
        }
        if !self.doctor_host.is_empty() {
            lines.push(Line::from(Span::styled(tr(k::DOCTOR_SECTION_CONFIG), head)));
            for (key, value) in &self.doctor_host {
                lines.push(label(key, value.clone()));
            }
        }
        lines.push(Line::from(Span::styled(
            format!("── {} ──", tr(k::DOCTOR_SECTION_TERMINAL)),
            dim,
        )));
        for entry in self.terminal_entries() {
            lines.push(label(&entry.label, entry.summary));
        }
        // 行宽钳制（与状态行同一截断原语；CJK 安全）。
        lines
            .into_iter()
            .map(|line| {
                let (head_text, truncated) = truncate_prefix(&line.to_string(), width);
                let mut text = head_text;
                if truncated {
                    text.push('…');
                }
                Line::from(Span::styled(text, dim))
            })
            .collect()
    }

    /// 退出摘要行 —— 「会话结束 · 标题 · N 轮 · /resume 提示」。
    /// 未开过会话（picker 直接退出）不打印。
    pub fn exit_summary_line(&self) -> Option<String> {
        if self.session_id.is_none() && self.current_turn == 0 {
            return None;
        }
        let mut parts = vec![tr(k::EXIT_ENDED).to_string()];
        let title = self
            .session_title
            .clone()
            .or_else(|| self.session_id.clone());
        if let Some(title) = title {
            parts.push(title);
        }
        parts.push(tw!(k::STATUS_TURNS, "n" => self.current_turn));
        parts.push(tr(k::EXIT_RESUME_HINT).to_string());
        Some(parts.join(" · "))
    }

    /// `/transcript` 转写失败提示（部分内容已打印、剩余丢弃，不重试 ——
    /// 重试会造成 scrollback 重复，违背 print-once）。
    pub fn set_transcript_failed_hint(&mut self) {
        self.show_toast(tr(k::TRANSCRIPT_FAILED), HintOutcome::Error);
        self.dirty = true;
    }

    /// `/transcript` 转写完成提示。
    pub fn set_transcript_done_hint(&mut self) {
        self.command_hint = Some(CommandHint::new(
            tr(k::TRANSCRIPT_DONE),
            HintOutcome::Success,
        ));
        self.dirty = true;
    }

    /// `/transcript` 空会话提示。
    pub fn set_transcript_empty_hint(&mut self) {
        self.command_hint = Some(CommandHint::new(
            tr(k::TRANSCRIPT_EMPTY),
            HintOutcome::Neutral,
        ));
        self.dirty = true;
    }

    /// `/transcript` 全量转写 —— 当前会话的全量投影，
    /// 紧凑文本形态（Grok 非 minimal 的 `/export` 同款取舍：纯字符串拼接、
    /// 无 layout/高亮，同步路径保持廉价；Grok minimal 的 ANSI 全保真形态
    /// 依赖其 pager 悬停，dsh 现阶段以 print-once + 回滚提示等价实现）。
    ///
    /// 只读投影：settled 节点全量（不做 /display 条目门控 ——
    /// 逃逸面的意义就是完整；遮蔽节点仍跳过），其后附 unsettled 流中内容
    /// 的当前投影。宽度按终端列折行（CJK 同 `wrap_line` 一致）。
    pub fn session_transcript_lines(&self, width: usize) -> Vec<Line<'static>> {
        let mut lines: Vec<Line<'static>> = Vec::new();
        let dim = crate::theme::muted();
        let thinking = Style::default()
            .fg(crate::theme::palette().thinking)
            .add_modifier(Modifier::DIM);
        let bold = Style::default().add_modifier(Modifier::BOLD);
        let push_wrapped = |lines: &mut Vec<Line<'static>>, line: Line<'static>| {
            for wrapped in wrap_line(&line, width.max(1)) {
                lines.push(wrapped);
            }
        };
        let mut has_content = false;
        // /transcript is the explicit full-detail escape: it bypasses the
        // display-item gate (never rewrites committed scrollback).
        for (_, block) in self.presentation.minimal_replay_blocks_all() {
            has_content = true;
            match block {
                MinimalReplayBlock::User { text } => {
                    lines.push(Line::from(""));
                    push_wrapped(
                        &mut lines,
                        Line::from(Span::styled(
                            format!("{} {text}", crate::theme::glyph(|g| &g.prompt_arrow)),
                            bold,
                        )),
                    );
                    lines.push(Line::from(""));
                }
                MinimalReplayBlock::Thinking { markdown } => {
                    push_wrapped(
                        &mut lines,
                        Line::from(Span::styled(tr(k::TRANSCRIPT_THINKING).to_string(), dim)),
                    );
                    for rendered in markdown.lines() {
                        push_wrapped(
                            &mut lines,
                            Line::from(Span::styled(rendered.to_string(), thinking)),
                        );
                    }
                    lines.push(Line::from(""));
                }
                MinimalReplayBlock::Assistant { content } => {
                    for rendered in content.lines() {
                        push_wrapped(&mut lines, Line::from(rendered.to_string()));
                    }
                    lines.push(Line::from(""));
                }
                MinimalReplayBlock::Tool {
                    name,
                    ok,
                    unfinished,
                    view,
                    reason,
                    promoted_job,
                    started_at,
                    finished_at,
                    node_id,
                } => {
                    // Transcript is read-only full history: keep one card per
                    // member and render its complete body; print-once history
                    // is never rewritten.
                    if let Some(view) = view {
                        let presenter = view
                            .get("title")
                            .and_then(|value| value.as_str())
                            .unwrap_or(&name)
                            .to_string();
                        // resolve the same shared node the live path uses
                        // (rows/args/error identity/late facts); the block's
                        // own fields are the honest fallback when it is gone.
                        let node = node_id.and_then(|id| self.presentation.node_by_id(id));
                        let facts = ToolFacts {
                            view: Some(&view),
                            fallback_name: &name,
                            presenter_title: &presenter,
                            body: "",
                            settled: true,
                            failed: !ok,
                            unfinished: node.map(|node| node.unfinished).unwrap_or(unfinished),
                            reason: reason.as_deref(),
                            promoted_job: promoted_job.as_deref(),
                            execution_rows: &node
                                .map(|node| node.plain_execution_rows())
                                .unwrap_or_default(),
                            raw_arguments: node.and_then(|node| node.raw_arguments()),
                            result_meta: node.and_then(|node| node.result_meta.as_ref()),
                            raw_result: node.and_then(|node| node.raw_result.as_ref()),
                            result_is_error: node
                                .and_then(|node| node.result_is_error)
                                .or_else(|| (!ok).then_some(true)),
                            working_dir: node.and_then(|node| node.working_dir.as_deref()),
                            error_name: node.and_then(|node| node.error_name.as_deref()),
                            error_code: node.and_then(|node| node.error_code.as_deref()),
                            started_at: node.and_then(|node| node.tool_started_at).or(started_at),
                            finished_at: node
                                .and_then(|node| node.tool_finished_at)
                                .or(finished_at),
                            // the transcript is full detail, but the
                            // duration facet is still the user's switch.
                            show_timing: self.minimal_item_on("toolTiming"),
                        };
                        for line in tool_card(
                            &facts,
                            width.max(1),
                            ToolDisplay::Expanded,
                            ToolTarget::Minimal,
                            None,
                        )
                        .into_lines()
                        {
                            push_wrapped(&mut lines, line);
                        }
                    } else {
                        push_wrapped(
                            &mut lines,
                            Line::from(Span::styled(
                                format!(
                                    "{} {name}",
                                    if ok {
                                        crate::status_symbols::glyph(
                                            crate::status_symbols::COMPLETED,
                                        )
                                    } else {
                                        crate::status_symbols::glyph(crate::status_symbols::FAILED)
                                    }
                                ),
                                dim,
                            )),
                        );
                    }
                    lines.push(Line::from(""));
                }
                MinimalReplayBlock::Marker { text } => {
                    push_wrapped(&mut lines, Line::from(Span::styled(text, dim)));
                }
                MinimalReplayBlock::Step { number } => {
                    push_wrapped(
                        &mut lines,
                        Line::from(Span::styled(format!("Step {number}"), dim)),
                    );
                }
                MinimalReplayBlock::Shell { title, body, .. }
                | MinimalReplayBlock::Generic { title, body } => {
                    push_wrapped(
                        &mut lines,
                        Line::from(Span::styled(format!("◆ {title}"), dim)),
                    );
                    if let Some(body) = body {
                        for rendered in body.lines() {
                            push_wrapped(
                                &mut lines,
                                Line::from(Span::styled(rendered.to_string(), dim)),
                            );
                        }
                    }
                    lines.push(Line::from(""));
                }
                MinimalReplayBlock::Error { text, .. } => {
                    push_wrapped(&mut lines, Line::from(Span::styled(text.clone(), dim)));
                }
                MinimalReplayBlock::Info { label, body, .. } => {
                    push_wrapped(
                        &mut lines,
                        Line::from(Span::styled(format!("◆ {label}"), dim)),
                    );
                    if let Some(body) = body {
                        for rendered in body.lines() {
                            push_wrapped(
                                &mut lines,
                                Line::from(Span::styled(rendered.to_string(), dim)),
                            );
                        }
                    }
                    lines.push(Line::from(""));
                }
            }
        }
        // 流中（unsettled）内容的当前投影 —— 转写是会话此刻的全量快照。
        let live = self.presentation.minimal_live_snapshot();
        if live.thinking.is_some() || live.assistant.is_some() || !live.tools.is_empty() {
            has_content = true;
            push_wrapped(
                &mut lines,
                Line::from(Span::styled(tr(k::TRANSCRIPT_LIVE), dim)),
            );
            if let Some(thinking) = live.thinking {
                for rendered in thinking.lines() {
                    push_wrapped(
                        &mut lines,
                        Line::from(Span::styled(rendered.to_string(), dim)),
                    );
                }
            }
            if let Some(assistant) = live.assistant {
                for rendered in assistant.lines() {
                    push_wrapped(&mut lines, Line::from(rendered.to_string()));
                }
            }
            for tool in &live.tools {
                push_wrapped(
                    &mut lines,
                    Line::from(Span::styled(
                        format!("{} {}", crate::status_symbols::running(), tool.name),
                        dim,
                    )),
                );
            }
            lines.push(Line::from(""));
        }
        if !has_content {
            return Vec::new();
        }
        let mut out = vec![Line::from(Span::styled(tr(k::TRANSCRIPT_TITLE), dim))];
        out.extend(lines);
        out
    }
}
