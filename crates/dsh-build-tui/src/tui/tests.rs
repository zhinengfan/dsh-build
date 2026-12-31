use super::*;
use crate::render::frame::*;
use ratatui::symbols;
use ratatui::widgets::{Block, Borders};

fn rendered_text(
    model: &mut TimelineModel,
    editor: &mut TextArea,
    width: u16,
    height: u16,
) -> String {
    let mut terminal = Terminal::new(transcript_mouse_recovery_tests::WritableBackend {
        inner: ratatui::backend::TestBackend::new(width, height),
    })
    .unwrap();
    render_frame(
        &mut terminal,
        model,
        editor,
        &mut TextAreaState::default(),
        true,
    )
    .unwrap();
    buffer_text(terminal.backend().inner.buffer())
}

fn buffer_text(buffer: &ratatui::buffer::Buffer) -> String {
    buffer
        .content
        .chunks(buffer.area.width as usize)
        .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn copy_receipts_and_interleaved_failure_are_shown_in_order() {
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    for payload in [
        serde_json::json!({"ok": true, "scope": "first"}),
        serde_json::json!({"ok": false, "reason": "denied"}),
        serde_json::json!({"ok": true, "scope": "third"}),
    ] {
        model.apply(
            &PresentationEvent::new(u32::MAX, kind::COPY_RESULT, payload).with_control(true),
        );
    }
    let first = model.toast().unwrap().1;
    model.expire_toast(first + std::time::Duration::from_secs(30));
    assert!(model.toast().unwrap().0.text.contains("first"));
    let screen = rendered_text(&mut model, &mut editor, 100, 30);
    assert!(screen.contains("first"), "{screen}");
    let shown = model.toast().unwrap().1;
    model.expire_toast(shown + std::time::Duration::from_secs(3));
    let screen = rendered_text(&mut model, &mut editor, 100, 30);
    assert!(screen.contains("denied"), "{screen}");
    let shown = model.toast().unwrap().1;
    model.dismiss_toast_after(Some(shown));
    let screen = rendered_text(&mut model, &mut editor, 100, 30);
    assert!(screen.contains("third"), "{screen}");
}

#[test]
fn general_error_does_not_overwrite_an_unpainted_copy_receipt() {
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            kind::COPY_RESULT,
            serde_json::json!({"ok": true, "scope": "first"}),
        )
        .with_control(true),
    );
    model.show_toast("Important failure", HintOutcome::Error);
    let frame = rendered_text(&mut model, &mut editor, 100, 30);
    assert!(frame.contains("first"), "{frame}");
    let shown = model.toast().unwrap().1;
    model.expire_toast(shown + std::time::Duration::from_secs(3));
    let frame = rendered_text(&mut model, &mut editor, 100, 30);
    assert!(frame.contains("Important failure"), "{frame}");
}

#[test]
fn copy_receipts_survive_narrow_render_and_new_session_clears_pending() {
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    for scope in ["one", "two"] {
        model.apply(
            &PresentationEvent::new(
                u32::MAX,
                kind::COPY_RESULT,
                serde_json::json!({"ok": true, "scope": scope}),
            )
            .with_control(true),
        );
    }
    let frame = rendered_text(&mut model, &mut editor, 44, 7);
    assert!(frame.contains("one"), "{frame}");
    assert_eq!(model.pending_results.len(), 1);
    model.reset_session_projection();
    assert!(model.toast().is_none());
    assert!(model.pending_results.is_empty());
}

#[test]
fn unread_copy_results_survive_session_switch_with_their_source() {
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    let mut model = TimelineModel::new();
    model.session_id = Some("old-session".into());
    for scope in ["first", "second"] {
        let mut event = PresentationEvent::new(
            u32::MAX,
            kind::COPY_RESULT,
            serde_json::json!({"ok": true, "scope": scope}),
        )
        .with_control(true);
        event.session_id = Some("old-session".into());
        model.apply(&event);
    }
    model.reset_session_projection();
    model.session_id = Some("new-session".into());
    let mut editor = TextArea::new();
    let frame = rendered_text(&mut model, &mut editor, 100, 30);
    assert!(
        frame.contains("Session") && frame.contains("old-session") && frame.contains("first"),
        "{frame}"
    );
    let shown = model.toast().unwrap().1;
    model.expire_toast(shown + std::time::Duration::from_secs(3));
    let frame = rendered_text(&mut model, &mut editor, 100, 30);
    assert!(
        frame.contains("Session") && frame.contains("old-session") && frame.contains("second"),
        "{frame}"
    );
    let mut late = PresentationEvent::new(
        u32::MAX,
        kind::COPY_RESULT,
        serde_json::json!({"ok": false, "reason": "late error"}),
    )
    .with_control(true);
    late.session_id = Some("old-session".into());
    model.apply(&late);
    model.result.as_mut().unwrap().receipt.1 -= std::time::Duration::from_secs(1);
    let shown = model.toast().unwrap().1;
    model.dismiss_toast_after(Some(shown));
    let frame = rendered_text(&mut model, &mut editor, 100, 30);
    assert!(
        frame.contains("Session") && frame.contains("old-session") && frame.contains("late error"),
        "{frame}"
    );
}

#[test]
fn copy_receipt_has_minimum_dwell_without_swallowing_input() {
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    model.apply(
        &PresentationEvent::new(u32::MAX, kind::COPY_RESULT, serde_json::json!({"ok": true}))
            .with_control(true),
    );
    rendered_text(&mut model, &mut editor, 100, 30);
    let shared = SharedState::new();
    handle_key(
        &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &shared,
        &mut editor,
        &mut model,
    );
    assert_eq!(editor.text(), "x");
    assert!(model.toast().is_some());
    model.result.as_mut().unwrap().receipt.1 -= std::time::Duration::from_secs(1);
    handle_key(
        &KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
        &shared,
        &mut editor,
        &mut model,
    );
    assert_eq!(editor.text(), "xy");
    assert!(model.toast().is_none());
}

#[test]
fn recently_painted_copy_gets_its_full_visibility_window_after_switch() {
    let mut model = TimelineModel::new();
    model.session_id = Some("old-session".into());
    let mut editor = TextArea::new();
    model.apply(
        &PresentationEvent::new(u32::MAX, kind::COPY_RESULT, serde_json::json!({"ok": true}))
            .with_control(true),
    );
    rendered_text(&mut model, &mut editor, 100, 30);
    model.reset_session_projection();
    model.session_id = Some("new-session".into());
    let shown = model.toast().unwrap().1;
    model.expire_toast(shown + std::time::Duration::from_secs(30));
    assert!(model.toast().is_some());
    let frame = rendered_text(&mut model, &mut editor, 100, 30);
    assert!(frame.contains("old-session"), "{frame}");
}

#[test]
fn foreign_command_failure_reports_its_source_without_touching_new_draft() {
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    let mut model = TimelineModel::new();
    model.session_id = Some("new-session".into());
    let mut editor = TextArea::new();
    editor.set_text("new draft");
    let mut event = PresentationEvent::new(
        u32::MAX,
        kind::COMMAND_RESULT,
        serde_json::json!({"text": "old failure", "outcome": "error"}),
    )
    .with_control(true);
    event.session_id = Some("old-session".into());
    model.apply(&event);
    let frame = rendered_text(&mut model, &mut editor, 100, 30);
    assert!(
        frame.contains("Session old-session") && frame.contains("old failure"),
        "{frame}"
    );
    assert_eq!(editor.text(), "new draft");
    assert!(model.command_hint.is_none());
}

#[test]
fn foreign_failure_clipped_in_reader_keeps_full_details_available() {
    let mut model = TimelineModel::new();
    model.session_id = Some("new-session".into());
    model
        .presentation_mut()
        .open_text_viewer("Reader", "original");
    let mut event = PresentationEvent::new(
        u32::MAX,
        kind::COMMAND_RESULT,
        serde_json::json!({"text": "diagnostic ".repeat(40), "outcome": "error"}),
    )
    .with_control(true);
    event.session_id = Some("old-session".into());
    model.apply(&event);
    let mut editor = TextArea::new();
    let frame = rendered_text(&mut model, &mut editor, 44, 7);
    assert!(frame.contains("diagnostic"), "{frame}");
    model.toggle_shortcuts();
    assert!(model.result_help_available(ResultHelpSource::Shortcuts));
}

#[test]
fn selection_receipts_cannot_claim_a_manual_copy_or_insert_a_quote() {
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    let mut model = TimelineModel::new();
    for kind in [kind::COPY_RESULT, kind::COMPOSER_QUOTE_RESULT] {
        model.apply(
            &PresentationEvent::new(
                u32::MAX,
                kind,
                serde_json::json!({"view":"old/1","requestId":"8","ok":true,
                    "status":"clipboard","markdown":"> old"}),
            )
            .with_control(true)
            .with_session_address("old"),
        );
    }
    assert!(model.reference_chips.is_empty());
    assert!(model.toast().is_none());
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            kind::COPY_RESULT,
            serde_json::json!({"requestId":"8","ok":true,"status":"sent","scope":"turn"}),
        )
        .with_control(true),
    );
    let hint = &model.toast().unwrap().0;
    assert_eq!(hint.text, "Sent to terminal");
    assert_eq!(hint.outcome, HintOutcome::Neutral);
}

#[test]
fn copy_file_fallback_stays_visible_and_reports_clipboard_failure() {
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    let mut model = TimelineModel::new();
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            kind::COPY_RESULT,
            serde_json::json!({"ok": true, "destination": "file", "path": "/tmp/copy.txt"}),
        )
        .with_control(true),
    );
    let (hint, shown) = model.toast().unwrap();
    assert_eq!(hint.outcome, HintOutcome::Warning);
    assert!(hint.text.contains("Clipboard unavailable"));
    let shown = *shown;
    model.expire_toast(shown + std::time::Duration::from_secs(4));
    assert!(model.toast().is_some());
}

#[cfg(test)]
mod terminal_env_quit_tests {
    //! 退出和弦随终端家族（Ctrl+Q / VS Code 家族
    //! Ctrl+D —— Grok keyboard-shortcuts.md:295-297）。纯注入矩阵，
    //! 不读进程环境。

    use super::*;

    fn env_for(program: Option<&str>) -> crate::terminal_env::TerminalEnv {
        crate::terminal_env::TerminalEnv::from_env(
            Some("xterm-256color"),
            program,
            None,
            None,
            None,
            None,
            None,
            true,
        )
    }

    #[test]
    fn plain_family_quits_on_ctrl_q_only() {
        let env = env_for(Some("apple_term"));
        assert_eq!(env.family, crate::terminal_env::TerminalFamily::Plain);
        let ctrl_q = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
        let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert!(is_quit_key_for(env, &ctrl_q));
        assert!(
            !is_quit_key_for(env, &ctrl_d),
            "Plain 家族 Ctrl+D 不是退出键"
        );
    }

    #[test]
    fn vscode_family_quits_on_ctrl_q_only() {
        let env = env_for(Some("vscode"));
        assert_eq!(env.family, crate::terminal_env::TerminalFamily::VsCode);
        let ctrl_q = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
        let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert!(
            is_quit_key_for(env, &ctrl_q),
            "阶段 1：全终端统一 Ctrl+Q 退出"
        );
        assert!(
            !is_quit_key_for(env, &ctrl_d),
            "已移除 VS Code Ctrl+D 退出兜底"
        );
    }
}

#[cfg(test)]
mod modal_backing_tests {
    //! 跟进：同帧浮层必须把覆盖区域的旧字符
    //! 换成底色空白——`Block.style(bg)` 单独使用只会重新着色（Buffer 保留
    //! symbol），旧帧文字因此透出。以下断言锁死「先 Clear 再铺底」的组合。

    use super::*;
    use crate::terminal::Terminal;
    use ratatui::backend::TestBackend;

    #[test]
    fn backing_replaces_underlying_glyphs() {
        let area = Rect::new(0, 0, 40, 20);
        let rect = Rect::new(5, 3, 30, 10);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|f| {
                let buf = f.buffer_mut();
                for y in area.top()..area.bottom() {
                    for x in area.left()..area.right() {
                        buf[(x, y)].set_char('X');
                    }
                }
                crate::render::sheet::paint_sheet_frame(
                    f,
                    &crate::render::sheet::SheetFrameLayout {
                        panel: rect,
                        backdrop: f.area(),
                        ..Default::default()
                    },
                    &crate::render::sheet::SheetFrameSpec::default(),
                );
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        // 覆盖区内：空白 + 主题底色，旧字符消失。
        let inner = &buf[(rect.x + rect.width / 2, rect.y + rect.height / 2)];
        assert_eq!(inner.symbol(), " ");
        assert_eq!(inner.bg, crate::theme::palette().surface);
        // 覆盖区外：底层内容原样保留。
        let outside = &buf[(area.x + 1, area.y + 1)];
        assert_eq!(outside.symbol(), "X");
    }

    #[test]
    fn backing_clears_a_wide_glyph_straddling_the_left_edge() {
        // 左缘跨界宽字符：head 在矩形外一列（x−1），续格在矩形内。只 Clear
        // 矩形会让终端保留 head、吞掉左边框并透出底层文字（真实 PTY 帧：
        // 「全部完成Execution facts」）。backing 必须把 head 一并清空。
        let area = Rect::new(0, 0, 40, 10);
        let rect = Rect::new(7, 2, 20, 6);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|f| {
                let buf = f.buffer_mut();
                for y in area.top()..area.bottom() {
                    for x in area.left()..area.right() {
                        buf[(x, y)].set_char('X');
                    }
                }
                let head = (rect.x - 1, rect.y + 2);
                buf[head].set_symbol("成");
                buf[(rect.x, rect.y + 2)].reset();
                crate::render::sheet::paint_sheet_frame(
                    f,
                    &crate::render::sheet::SheetFrameLayout {
                        panel: rect,
                        backdrop: f.area(),
                        ..Default::default()
                    },
                    &crate::render::sheet::SheetFrameSpec::default(),
                );
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        assert_eq!(
            buf[(rect.x - 1, rect.y + 2)].symbol(),
            " ",
            "跨界宽字符 head 必须清空，否则终端的左边框被吞"
        );
        assert_eq!(buf[(rect.x, rect.y + 2)].symbol(), "│");
        // 矩形外、非跨界的底层内容仍保留。
        assert_eq!(buf[(rect.x - 2, rect.y + 2)].symbol(), "X");
        assert_eq!(buf[(rect.x - 1, rect.y)].symbol(), "X");
    }

    #[test]
    fn backing_keeps_padding_opaque_behind_short_lines() {
        // 生产顺序重演：backing → 带边框 Block → 短行 Paragraph。行尾之后的
        // padding 区不能残留 'X'（旧帧透字回归路径）。
        let rect = Rect::new(0, 0, 20, 6);
        let mut terminal = Terminal::new(TestBackend::new(20, 6)).unwrap();
        terminal
            .draw(|f| {
                let buf = f.buffer_mut();
                for y in 0..6 {
                    for x in 0..20 {
                        buf[(x, y)].set_char('X');
                    }
                }
                crate::render::sheet::paint_sheet_frame(
                    f,
                    &crate::render::sheet::SheetFrameLayout {
                        panel: rect,
                        backdrop: f.area(),
                        ..Default::default()
                    },
                    &crate::render::sheet::SheetFrameSpec::default(),
                );
                f.render_widget(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_set(symbols::border::ROUNDED)
                        .border_style(Style::default().fg(Color::DarkGray)),
                    rect,
                );
                f.render_widget(
                    Paragraph::new("short"),
                    Rect::new(1, 1, rect.width - 2, rect.height - 2),
                );
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        for x in (rect.x + 7)..(rect.right() - 1) {
            let cell = &buf[(x, rect.y + 2)];
            assert_eq!(cell.symbol(), " ", "旧字符在 ({},{}) 透出", x, rect.y + 2);
            assert_eq!(cell.bg, crate::theme::palette().surface);
        }
    }

    #[test]
    fn reader_layout_centers_within_the_available_area() {
        for (width, height) in [(100, 32), (80, 24), (60, 20), (44, 12), (44, 7), (300, 60)] {
            let area = Rect::new(2, 3, width, height);
            let layout = crate::render::sheet::DocDialog::reader_layout(area);
            assert_eq!(area.intersection(layout.panel), layout.panel);
            assert_eq!(
                layout.panel.x,
                area.x + (area.width - layout.panel.width) / 2
            );
            assert_eq!(
                layout.panel.y,
                area.y + (area.height - layout.panel.height) / 2
            );
            assert!(!layout.body.is_empty());
            assert_eq!(layout.panel.intersection(layout.body), layout.body);
        }
    }

    #[test]
    fn reader_layout_is_bounded_at_tiny_sizes() {
        for height in 1..=8 {
            let area = Rect::new(0, 0, 40, height);
            let layout = crate::render::sheet::DocDialog::reader_layout(area);
            assert!(layout.panel.is_empty() || area.intersection(layout.panel) == layout.panel);
            assert_eq!(layout.panel.is_empty(), height < 4);
        }
    }

    #[test]
    fn quickref_scroll_reaches_wrapped_entry_continuations() {
        // 速查的滚动与钳制按**物理行**（标题 + 条目折行
        // 后）进行。旧实现按逻辑行 skip/take、再交给 `Paragraph::wrap` 二次
        // 折行：一条说明的续行永远到不了屏幕（↓ 只跳逻辑条目），且滚动总量与
        // 实际可显示的行数对不上。
        let area = Rect::new(0, 0, 40, 20); // 窄面板：条目说明必须折行
        let mut model = TimelineModel::new();
        model.toggle_shortcuts();
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|f| render_shortcuts_overlay(f, &mut model, area))
            .unwrap();
        let body = model.sheet.layout.body;
        let inner_h = usize::from(body.height);
        let inner_w = usize::from(body.width);

        let all: Vec<String> = model
            .shortcuts_mut()
            .physical_lines(inner_w)
            .iter()
            .map(ToString::to_string)
            .collect();
        let total = all.len();
        assert!(
            total > inner_h,
            "fixture: quickref overflows the panel ({total} > {inner_h})"
        );
        // 续行 = 不是标题、不是分组标题（── …）、也不是条目首行（两空格缩进）。
        let continuation = (1..total)
            .find(|&i| {
                let row = &all[i];
                !row.trim().is_empty() && !row.starts_with("  ") && !row.starts_with("──")
            })
            .expect("fixture: at least one entry wraps at this width");
        assert!(
            continuation + inner_h <= total,
            "fixture: the first continuation sits inside a full window"
        );

        let squeeze = |text: &str| {
            text.chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
        };
        let draw_rows = |model: &mut TimelineModel| -> Vec<String> {
            let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
            terminal
                .draw(|f| render_shortcuts_overlay(f, model, area))
                .unwrap();
            let buf = terminal.backend().buffer();
            (body.top()..body.bottom())
                .map(|y| {
                    (body.left()..body.right())
                        .map(|x| buf[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect()
        };

        // ↓ 每次一行物理行：滚到「续行恰在窗口第一行」，续行必须显形。
        model.shortcuts_mut().set_viewport(inner_h, total);
        model.shortcuts_mut().scroll_by(continuation as isize);
        assert_eq!(model.shortcuts_mut().scroll, continuation);
        let rows = draw_rows(&mut model);
        assert_eq!(rows.len(), inner_h);
        let expected: Vec<String> = all[continuation..continuation + inner_h]
            .iter()
            .map(|row| squeeze(row))
            .collect();
        let actual: Vec<String> = rows.iter().map(|row| squeeze(row)).collect();
        assert_eq!(
            actual, expected,
            "the visible window must be the physical rows [scroll, scroll+inner_h)"
        );

        // 物理末行可达：↓ 到底后窗口最后一行 = 速查表最后一条物理行。
        model.shortcuts_mut().scroll_by(isize::MAX);
        assert_eq!(model.shortcuts_mut().scroll, total - inner_h);
        let rows = draw_rows(&mut model);
        assert_eq!(
            squeeze(&rows[inner_h - 1]),
            squeeze(&all[total - 1]),
            "the last physical row must be reachable by scrolling"
        );
    }

    #[test]
    fn quickref_panel_geometry_centered_with_margin() {
        for (w, h) in [(100, 30), (22, 6), (23, 6), (1, 1), (24, 5), (24, 7)] {
            let area = Rect::new(0, 0, w, h);
            let mut model = TimelineModel::new();
            model.toggle_shortcuts();
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|f| render_shortcuts_overlay(f, &mut model, area))
                .unwrap();
            let rect = model.shortcuts_mut().panel;
            assert_eq!(
                rect.intersection(area),
                rect,
                "{w}x{h}: card stays within the frame"
            );
            assert!((i32::from(rect.x) * 2 + i32::from(rect.width) - i32::from(w)).abs() <= 1);
            assert!((i32::from(rect.y) * 2 + i32::from(rect.height) - i32::from(h)).abs() <= 1);
            if w == 100 {
                assert!(rect.width >= 32 && rect.width < 96);
                assert!(rect.y > 0 && rect.bottom() < area.bottom());
                let layout = &model.sheet.layout;
                assert_eq!(rect, layout.panel);
                assert!(!layout.footer.unwrap().intersects(layout.body));
            }
        }
    }
}

#[cfg(test)]
mod token_and_picker_window_tests {
    //! 对抗性 回归：活跃 token 扫描的全角空格字节偏移
    //! （崩溃路径）+ 选择器长列表的视口裁剪。

    use super::*;

    #[test]
    fn last_token_span_advances_over_multibyte_whitespace() {
        // CJK 全角空格（U+3000, 3 字节）在活跃 token 之前：旧的 `idx + 1`
        // 落在字符中间，后续 `&text[start..end]` 切片 panic 并退出 TUI。
        let (start, end) = last_token_span("echo\u{3000}fi").expect("active token");
        assert_eq!(start, "echo\u{3000}".len(), "skip the full whitespace char");
        assert_eq!(&"echo\u{3000}fi"[start..end], "fi");
        // NEL（U+0085, 2 字节）同样按完整字符推进。
        let (start, end) = last_token_span("a\u{0085}b2").expect("active token");
        assert_eq!(&"a\u{0085}b2"[start..end], "b2");
    }

    #[test]
    fn last_token_span_edge_cases_do_not_panic() {
        assert_eq!(last_token_span(""), None, "empty text");
        assert_eq!(
            last_token_span("word \u{3000}"),
            None,
            "trailing whitespace"
        );
        assert_eq!(
            last_token_span("single"),
            Some((0, 6)),
            "no whitespace at all"
        );
        let (start, end) = last_token_span("a b").expect("token");
        assert_eq!((start, end), (2, 3));
    }

    #[test]
    fn picker_visible_window_keeps_the_cursor_row_visible() {
        // 全部放得下：原样返回（零行为变化）。
        assert_eq!(picker_visible_window(3, 1, 5), 0..3);
        assert_eq!(picker_visible_window(0, 0, 5), 0..0);
        // 高度 0（极小面板守卫）：原样返回（渲染层在 0 高度矩形不画内容）。
        assert_eq!(picker_visible_window(5, 2, 0), 0..5);
        // 顶部行：窗口从 0 开始。
        assert_eq!(picker_visible_window(10, 0, 5), 0..5);
        // 底部行：选中行是窗口最后一行（Enter 不再确认屏幕外行）。
        assert_eq!(picker_visible_window(10, 9, 5), 5..10);
        // 中间行：跟随光标滑动（1..6 的窗口内 4 为最后一行、仍可见）。
        assert_eq!(picker_visible_window(10, 4, 5), 0..5);
        assert_eq!(picker_visible_window(10, 5, 5), 1..6);
        // 恰好超出 1 行：窗口尾部贴住末尾。
        assert_eq!(picker_visible_window(11, 10, 5), 6..11);
        for cursor in 0..11 {
            let w = picker_visible_window(11, cursor, 5);
            assert!(
                w.start <= cursor && cursor < w.end,
                "cursor {cursor} must stay in {w:?}"
            );
        }
    }

    #[test]
    fn settle_picker_window_moves_only_when_the_cursor_leaves_the_window() {
        // 用户：窗口位置是持久状态。光标在窗口内上下移动时
        // 窗口不动；越出顶部/底部才滚；缩放（avail 变化）只夹取、不重置。
        let heights = [1usize; 8];
        let mut anchor = 0usize;
        // 打开：窗口从 0 开始，刚好装 4 条。
        assert_eq!(settle_picker_window(&heights, &mut anchor, 0, 4), (0..4, 4));
        // 窗口内下移：高亮换、窗口不动。
        for cursor in 1..4 {
            assert_eq!(
                settle_picker_window(&heights, &mut anchor, cursor, 4),
                (0..4, 4),
                "cursor {cursor} inside the window must not scroll"
            );
        }
        // 越出底部：只前进到光标整块贴窗口底。
        assert_eq!(settle_picker_window(&heights, &mut anchor, 4, 4), (1..5, 4));
        assert_eq!(anchor, 1);
        // 回到窗口顶部仍不滚；再上一步才上滚一行。
        assert_eq!(settle_picker_window(&heights, &mut anchor, 1, 4), (1..5, 4));
        assert_eq!(anchor, 1);
        assert_eq!(settle_picker_window(&heights, &mut anchor, 0, 4), (0..4, 4));
        assert_eq!(anchor, 0);
        // 底部夹取后回到上方：窗口保留当前位置，不弹回顶部。
        assert_eq!(settle_picker_window(&heights, &mut anchor, 7, 4), (4..8, 4));
        assert_eq!(anchor, 4);
        assert_eq!(settle_picker_window(&heights, &mut anchor, 5, 4), (4..8, 4));
        assert_eq!(anchor, 4);
        // 缩放变小：窗口只前移到能装下光标，不重置到 0。
        assert_eq!(settle_picker_window(&heights, &mut anchor, 5, 2), (4..6, 2));
        assert_eq!(anchor, 4);
        // 窗口变大：已经到末条但底部还有余量 → 向上补齐（不留不必要空白），
        // 光标仍在窗口内。
        assert_eq!(settle_picker_window(&heights, &mut anchor, 5, 6), (2..8, 6));
        assert_eq!(anchor, 2);
        assert!(2 <= 5 && 5 < 8, "补齐后光标仍可见");
        // 全部行都放得下：窗口恒从 0 起（历史锚点不留下顶部空白/藏行）。
        let mut anchor = 4usize;
        assert_eq!(settle_picker_window(&heights, &mut anchor, 1, 8), (0..8, 8));
        assert_eq!(anchor, 0);
        assert_eq!(
            settle_picker_window(&heights, &mut anchor, 7, 20),
            (0..8, 8)
        );
        assert_eq!(anchor, 0);
        // 底部补齐不会把光标推出窗口：折行末条（2 行）与余量刚好。
        let wrapped_tail = [1usize, 1, 1, 2];
        let mut anchor = 3usize;
        assert_eq!(
            settle_picker_window(&wrapped_tail, &mut anchor, 3, 5),
            (0..4, 5)
        );
        assert_eq!(anchor, 0);
        // 余量只够再补一条时，只补到光标仍整块可见为止。
        let mut anchor = 3usize;
        assert_eq!(
            settle_picker_window(&wrapped_tail, &mut anchor, 3, 3),
            (2..4, 3)
        );
        assert_eq!(anchor, 2);
        // 没到末条时不做向上补齐：窗口仍按锚点（不把内容往上拽）。
        let mut anchor = 2usize;
        assert_eq!(settle_picker_window(&heights, &mut anchor, 2, 3), (2..5, 3));
        assert_eq!(anchor, 2);
        // 折行会话（占 2 物理行）按整块可见：装不下时从它首行开始。
        let wrapped = [1usize, 2, 1, 1];
        let mut anchor = 0usize;
        assert_eq!(settle_picker_window(&wrapped, &mut anchor, 1, 2), (1..2, 2));
        assert_eq!(settle_picker_window(&wrapped, &mut anchor, 0, 2), (0..1, 1));
        // 空候选区与零可用行不 panic，也不丢窗口位置（滤镜清空再切回来
        // 应回到原窗口，而不是被拉回顶部）。
        let mut anchor = 3usize;
        assert_eq!(settle_picker_window(&[], &mut anchor, 0, 4), (0..0, 0));
        assert_eq!(anchor, 3, "empty list must not reset the window");
        assert_eq!(settle_picker_window(&heights, &mut anchor, 0, 0), (0..0, 0));
        assert_eq!(anchor, 3, "zero avail must not reset the window");
    }
}

#[cfg(test)]
mod batch2_picker_geometry_brand_tests {
    //! 四 picker 统一几何（折行悬挂缩进 / 高度上限）
    //! 与品牌 hero的单元回归。

    use super::*;

    #[test]
    fn dbg_fit() {
        let long = "  ▸ deepseek-v4-exp  深度求索旗舰模型：上下文窗口 128K，推理能力强，工具调用稳定（当前）".to_string();
        let lines = fit_picker_lines(vec![Line::from(long.clone())], 40);
        for l in &lines {
            println!("ROW[{}] `{}`", l.to_string().chars().count(), l);
        }
    }

    #[test]
    fn fit_picker_lines_wraps_overwide_rows_with_hanging_indent() {
        // 超宽行（含 CJK）折成多行，续行带 4 格悬挂缩进，关键字段不截断。
        let long = "  ▸ deepseek-v4-exp  深度求索旗舰模型：上下文窗口 128K，推理能力强，工具调用稳定（当前）".to_string();
        let lines = fit_picker_lines(vec![Line::from(long.clone())], 40);
        assert!(lines.len() > 1, "超宽行应折行: {lines:?}");
        for line in &lines {
            let w = UnicodeWidthStr::width(line.to_string().as_str());
            assert!(w <= 40, "每行宽度不得越过 max_width: {w} `{line}`");
        }
        let joined: String = lines
            .iter()
            .map(|l| l.to_string().replace(' ', ""))
            .collect();
        assert!(
            joined.contains("（当前）"),
            "行尾关键字段不被截断丢弃（折行可跨行拼接）"
        );
        // 续行悬挂缩进。
        assert!(
            lines[1..].iter().all(|l| l.to_string().starts_with("    ")),
            "续行 4 格悬挂缩进: {lines:?}"
        );
        // 放得下的行原样保留。
        let short = vec![Line::from("  ▸ ok")];
        let same = fit_picker_lines(short, 40);
        assert_eq!(same.len(), 1);
        assert_eq!(same[0].to_string(), "  ▸ ok");
    }

    #[test]
    fn sheet_layout_reserves_footer_and_clamps_body() {
        use crate::render::sheet::{SheetFrameLayout, SheetFrameSpec};
        for (width, height) in [(100, 32), (80, 24), (60, 20), (44, 12), (44, 7)] {
            let base = Rect::new(2, 3, width, height);
            let layout = SheetFrameLayout::compute(
                base,
                &SheetFrameSpec {
                    preferred_rows: 40,
                    row_count: 40,
                    footer: Some("Esc".into()),
                    ..Default::default()
                },
            );
            assert_eq!(base.intersection(layout.panel), layout.panel);
            assert!(layout.panel.height <= 24);
            assert!(!layout.body.is_empty());
            assert_eq!(layout.footer.unwrap().y, layout.body.bottom());
            assert_eq!(layout.row_rects.len(), layout.body.height as usize);
        }
    }

    #[test]
    fn brand_hero_lines_center_logo_version_and_cwd() {
        let lines = brand_hero_lines(80, Some("/tmp/demo"));
        let text: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        // 居中 logo（盒式 wordmark）+ 版本徽章 + cwd 行。
        assert!(text.iter().any(|l| l.contains("dsh-build")), "{text:?}");
        assert!(
            text.iter()
                .any(|l| l.contains(&format!("v{}", crate::VERSION))
                    && l.contains("DeepSeek Harness")),
            "版本徽章行: {text:?}"
        );
        assert!(
            text.iter().any(|l| l.contains("/tmp/demo")),
            "cwd 行: {text:?}"
        );
        // 居中：logo 行左侧留白 ≈ 右侧留白（±1）。
        let logo = text.iter().find(|l| l.contains("dsh-build")).unwrap();
        let stripped = logo.trim_end();
        let pad = stripped.len() - stripped.trim_start().len();
        let content_w = UnicodeWidthStr::width(stripped.trim_start());
        let right = 80 - pad - content_w;
        assert!(
            pad.abs_diff(right) <= 1,
            "居中: pad={pad} right={right} content={content_w}"
        );
        // 每行不越过可用宽度。
        for line in &text {
            assert!(
                UnicodeWidthStr::width(line.to_string().as_str()) <= 80,
                "hero 行宽 ≤ width: {line}"
            );
        }
        // 超长 cwd 前缀截断到可用宽度（不破版）。
        let long_cwd = "/".repeat(200);
        let lines = brand_hero_lines(80, Some(long_cwd.as_str()));
        for line in &lines {
            assert!(
                UnicodeWidthStr::width(line.to_string().as_str()) <= 80,
                "cwd 截断后仍 ≤ width"
            );
        }
    }
}

#[cfg(test)]
mod r1_picker_overlay_tests {
    //! 根因回归：`/model` 与裸 `/permission`
    //! 打开的浮层此前**从未被渲染**（`render_lines` 已实现、ingress/按键路由
    //! 已接，唯独缺 overlay 渲染调用）——picker 隐形地开着，用户看不到任何
    //! 选项。此测试锁死「picker 打开 → 对应 overlay 把选项与标题画进 buffer」。

    use super::*;
    use crate::terminal::Terminal;
    use ratatui::backend::TestBackend;

    /// 把 TestBackend buffer 里所有 cell 的符号拼成一个字符串（供断言
    /// contains）。全角字符在 buffer 里占 2 cell（第 2 cell 为空），逐 cell 拼接
    /// 会插入空格，故剥离所有空白再拼接——断言也用无空白的子串。
    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| {
                cell.symbol()
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn model_picker_open_renders_title_and_options() {
        let mut model = TimelineModel::new();
        // 扁平载荷（全目录条目，provider 为行元数据）。
        let payload = serde_json::json!({
            "stage": "flat",
            "revision": 1,
            "models": [
                { "provider": "deepseek-official", "id": "deepseek-chat", "name": "DeepSeek" },
                { "provider": "other", "id": "other-model", "name": "Other Provider" },
            ],
            "current": { "provider": "deepseek-official", "model": "deepseek-chat" },
        });
        model.model_picker = Some(ModelPicker::from_payload(&payload).unwrap());

        let area = Rect::new(0, 0, 100, 30);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|f| {
                let buf = f.buffer_mut();
                for y in 0..area.height {
                    for x in 0..area.width {
                        buf[(x, y)].set_char('X');
                    }
                }
                render_model_picker_overlay(f, &mut model, area);
            })
            .unwrap();
        let text = buffer_text(&terminal);
        assert!(text.contains("DeepSeek"), "模型条目应可见: {text}");
        assert!(text.contains("选择模型"), "标题应含选择模型: {text}");
        assert!(text.contains("选择模型"), "阶段头应可见: {text}");
        assert!(
            text.contains("other"),
            "provider 行元数据应可见（空白剥离后）: {text}"
        );
    }

    #[test]
    fn permission_picker_open_renders_title_and_options() {
        let mut model = TimelineModel::new();
        let payload = serde_json::json!({
            "revision": 1,
            "currentValue": "read-only",
            "options": [
                { "value": "read-only", "name": "Read-only" },
                { "value": "workspace-write", "name": "Workspace write" },
                { "value": "danger-full-access", "name": "Danger full access", "sandbox": "danger-full-access" },
            ],
        });
        model.permission_picker = Some(PermissionPicker::from_payload(&payload).unwrap());

        let area = Rect::new(0, 0, 100, 30);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|f| {
                let buf = f.buffer_mut();
                for y in 0..area.height {
                    for x in 0..area.width {
                        buf[(x, y)].set_char('X');
                    }
                }
                render_permission_picker_overlay(f, &mut model, area);
            })
            .unwrap();
        let text = buffer_text(&terminal);
        // 行名经映射表折算（zh 表；载荷名 "Read-only" 是官方英文）。
        assert!(text.contains("只读"), "preset 选项应可见: {text}");
        assert!(text.contains("选择权限"), "标题应含选择权限: {text}");
        assert!(text.contains("只读（当前）"), "应标出当前权限: {text}");
        assert!(text.contains("完全访问!"), "危险权限仍应显式标出: {text}");
    }

    #[test]
    fn permission_mouse_selects_without_arming_and_clears_an_armed_choice_on_change() {
        use crossterm::event::{MouseButton, MouseEventKind};

        let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
        let mut model = TimelineModel::new();
        model.permission_picker = PermissionPicker::from_payload(&serde_json::json!({
            "revision": 1,
            "currentValue": "read-only",
            "options": [
                { "value": "read-only", "name": "Read-only" },
                { "value": "danger-full-access", "name": "Full access", "sandbox": "danger-full-access" },
            ],
        }));
        let mut editor = TextArea::new();
        let mut point_at = |model: &mut TimelineModel, label: &str| {
            let screen = rendered_text(model, &mut editor, 100, 30);
            let (row, line) = screen
                .lines()
                .enumerate()
                .find(|(_, line)| line.contains(label))
                .unwrap();
            let column = UnicodeWidthStr::width(&line[..line.find(label).unwrap()]);
            MouseEvent {
                kind: MouseEventKind::Moved,
                column: column as u16,
                row: row as u16,
                modifiers: KeyModifiers::NONE,
            }
        };

        let mut event = point_at(&mut model, "Full access");
        assert!(model.handle_sheet_mouse(&event).unwrap().is_empty());
        assert_eq!(model.permission_picker().unwrap().cursor, 0);
        event.kind = MouseEventKind::Down(MouseButton::Left);
        assert!(model.handle_sheet_mouse(&event).unwrap().is_empty());
        event.kind = MouseEventKind::Up(MouseButton::Left);
        assert!(model.handle_sheet_mouse(&event).unwrap().is_empty());
        assert_eq!(model.permission_picker().unwrap().cursor, 1);
        assert!(!model.permission_picker().unwrap().confirm_danger);

        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert!(handle_permission_picker_key(&enter, &mut model).is_empty());
        assert!(model.permission_picker().unwrap().confirm_danger);
        let mut event = point_at(&mut model, "Read-only");
        event.kind = MouseEventKind::Down(MouseButton::Left);
        assert!(model.handle_sheet_mouse(&event).unwrap().is_empty());
        assert_eq!(model.permission_picker().unwrap().cursor, 0);
        assert!(!model.permission_picker().unwrap().confirm_danger);
    }

    #[test]
    fn closed_or_absent_picker_renders_nothing() {
        // 无 picker：buffer 保持全 'X'（overlay 不画任何东西）。
        let mut model = TimelineModel::new();
        let area = Rect::new(0, 0, 100, 30);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|f| {
                let buf = f.buffer_mut();
                for y in 0..area.height {
                    for x in 0..area.width {
                        buf[(x, y)].set_char('X');
                    }
                }
                render_model_picker_overlay(f, &mut model, area);
                render_permission_picker_overlay(f, &mut model, area);
            })
            .unwrap();
        let text = buffer_text(&terminal);
        assert!(
            !text.contains("选择provider"),
            "无 picker 不应画 model 浮层: {text}"
        );
        assert!(
            !text.contains("选择权限预设"),
            "无 picker 不应画 permission 浮层: {text}"
        );
    }

    #[test]
    fn resume_picker_pinned_footer_stays_visible_on_an_overflowing_list() {
        // 真实会话量下候选列表越过浮层高度上限，内滚
        // 视口曾把 RESUME_FOOTER 键位提示裁出屏（i18n 已更新但用户看不到）。
        // 修复后 footer 钉在内区底行常显，列表行让出 1 行。
        let mut model = TimelineModel::new();
        let sessions: Vec<serde_json::Value> = (0..30)
            .map(|i| {
                serde_json::json!({
                    "sessionId": format!("s{i:02}"),
                    "title": format!("会话{i:02}"),
                })
            })
            .collect();
        model.resume_picker = Some(
            ResumePicker::from_payload(&serde_json::json!({
                "sessions": sessions,
            }))
            .unwrap(),
        );

        // 内区 ≈ 12 行 << 32 行内容（版本 + 滤镜 + 30 行候选 + footer）→ 必然内滚。
        let area = Rect::new(0, 0, 60, 14);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|f| {
                let buf = f.buffer_mut();
                for y in 0..area.height {
                    for x in 0..area.width {
                        buf[(x, y)].set_char('X');
                    }
                }
                render_resume_picker_overlay(f, &mut model, area);
            })
            .unwrap();
        let text = buffer_text(&terminal);
        assert!(
            text.contains("Esc关闭"),
            "footer must stay pinned while the list scrolls: {text}"
        );
        assert!(
            text.contains("↑↓选择"),
            "footer key guide must stay pinned: {text}"
        );
        assert!(
            text.contains("会话00"),
            "first list row still visible: {text}"
        );
    }

    #[test]
    fn resume_picker_current_session_is_a_list_row_without_a_header_duplicate() {
        // 用户批准的重设计：当前会话直接出现在原列表里（`▶` 字形 +
        // 自己的 `◆` 运行状态），页头独立的「当前：…」行已移除 —— 它既难找到，
        // 也和行内状态重复。行只显示标题（id 在 `v` 详情里），故这里按标题断言。
        let current = "session-11111111-1111-4111-8111-111111111111";
        let mut model = TimelineModel::new();
        model.resume_picker = Some(
            ResumePicker::from_payload(&serde_json::json!({
                "sessions": [
                    { "sessionId": "session-other", "title": "别的会话" },
                    { "sessionId": current, "title": "当前会话", "running": true },
                ],
                "snapshotId": 5,
                "revision": 5,
                "currentSessionId": current,
            }))
            .unwrap(),
        );

        let area = Rect::new(0, 0, 60, 20);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|f| {
                let buf = f.buffer_mut();
                for y in 0..area.height {
                    for x in 0..area.width {
                        buf[(x, y)].set_char('X');
                    }
                }
                render_resume_picker_overlay(f, &mut model, area);
            })
            .unwrap();
        let text = buffer_text(&terminal);
        assert!(!text.contains("当前："), "页头独立当前行已移除: {text}");
        let rows: Vec<&str> = text.split('\n').collect();
        let current_rows: Vec<&str> = rows
            .iter()
            .copied()
            .filter(|row| row.contains("当前会话"))
            .collect();
        assert_eq!(current_rows.len(), 1, "当前会话只占一行: {text}");
        let current_row = current_rows[0];
        assert!(
            current_row.contains('●'),
            "当前行带 `●`（当前）字形: {current_row}"
        );
        assert!(
            current_row.contains('◆'),
            "运行状态显示在当前行本身: {current_row}"
        );
        assert!(
            !current_row.contains(current),
            "默认行不显示 id（完整 id 在 v 详情里）: {current_row}"
        );
        assert!(
            text.contains("别的会话"),
            "候选行照常渲染（当前行不吞列表）: {text}"
        );
    }

    /// 把 TestBackend 的每个物理行取出来（去掉 `fit_picker_lines` 给全角字补的
    /// 续格空白，供文字断言；单列字形如 `▸` 仍保留原列）。
    fn screen_rows(terminal: &Terminal<TestBackend>) -> Vec<String> {
        let buffer = terminal.backend().buffer();
        let width = buffer.area.width;
        let mut rows = Vec::new();
        for y in 0..buffer.area.height {
            let mut row = String::new();
            for x in 0..width {
                row.push_str(buffer[(x, y)].symbol());
            }
            rows.push(row.split_whitespace().collect::<Vec<_>>().join(""));
        }
        rows
    }

    /// 面板重设计：光标在可视区域内上下移动时列表不滚动；只有光标越过
    /// 视口边缘才滚动（逐行推进，不整屏跳）。
    #[test]
    fn resume_picker_scrolls_only_when_the_cursor_reaches_the_edge() {
        let sessions: Vec<serde_json::Value> = (0..30)
            .map(|i| {
                serde_json::json!({
                    "sessionId": format!("session-row-{i:02}"),
                    "title": format!("会话{i:02}"),
                })
            })
            .collect();
        let mut model = TimelineModel::new();
        model.resume_picker =
            Some(ResumePicker::from_payload(&serde_json::json!({ "sessions": sessions })).unwrap());
        let area = Rect::new(0, 0, 60, 20);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let mut render = |model: &mut TimelineModel| {
            terminal
                .draw(|f| {
                    let buf = f.buffer_mut();
                    for y in 0..area.height {
                        for x in 0..area.width {
                            buf[(x, y)].set_char(' ');
                        }
                    }
                    render_resume_picker_overlay(f, model, area);
                })
                .unwrap();
            screen_rows(&terminal)
        };

        let first_row = |rows: &[String]| -> String {
            rows.iter()
                .find(|row| row.contains("会话0"))
                .map(|row| row.replace('▎', ""))
                .unwrap_or_default()
        };
        let start = render(&mut model);
        let start_first = first_row(&start);
        assert!(start_first.contains("会话00"), "首帧从首行开始: {start:?}");

        // 视口内的前几次 ↓ 只移动高亮，列表起点不动。
        for _ in 0..3 {
            model
                .resume_picker_mut()
                .unwrap()
                .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        }
        let rows = render(&mut model);
        assert_eq!(
            first_row(&rows),
            start_first,
            "光标在可视区内移动时列表不滚动: {rows:?}"
        );
        assert!(
            rows.iter()
                .any(|row| row.contains('▎') && row.contains("会话03")),
            "高亮行随光标下移: {rows:?}"
        );

        // 继续走到视口底端之后列表才开始滚动（首行离开屏幕）。
        for _ in 0..20 {
            model
                .resume_picker_mut()
                .unwrap()
                .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        }
        let scrolled = render(&mut model);
        assert!(
            !scrolled.iter().any(|row| row.contains("会话00")),
            "越过边缘后列表滚动: {scrolled:?}"
        );
        assert!(
            scrolled
                .iter()
                .any(|row| row.contains("▎") && row.contains("会话23")),
            "高亮仍在视口内: {scrolled:?}"
        );
    }

    /// 用户实测（三条同源缺陷）：
    /// ① 长列表向下走到底继续按 `↓` 时整屏内容跟着跳（环回 + 页头随列表滚出
    /// 面板）。修复后箭头两端夹取，页头（版本 / 过滤页 / 搜索行）与 footer
    /// 钉住，只有候选区窗口滚动。
    /// ② 「选项似乎一直固定在面板最后一条」—— 判读的对照锚点本是页头；页头被
    /// 滚走后，行内唯一稳定的锚就只剩面板最后一条。页头常显后该歧义消失。
    /// ③ 行与高亮及回车目标必须一致：逐帧核对「带 `▎` 的行」与
    /// `selected_session_id()`（Enter 携带的 id）是同一行。
    #[test]
    fn resume_picker_keeps_header_pinned_and_highlight_matches_enter_target() {
        let sessions: Vec<serde_json::Value> = (0..30)
            .map(|i| {
                serde_json::json!({
                    "sessionId": format!("session-row-{i:02}"),
                    "title": format!("会话{i:02}"),
                })
            })
            .collect();
        let mut model = TimelineModel::new();
        model.resume_picker = Some(
            ResumePicker::from_payload(&serde_json::json!({
                "sessions": sessions,
            }))
            .unwrap(),
        );
        // 30 行候选 + 页头 + footer 远超内区（16 行窗），必然滚动。
        let area = Rect::new(0, 0, 60, 16);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let mut render = |model: &mut TimelineModel| {
            terminal
                .draw(|f| {
                    let buf = f.buffer_mut();
                    for y in 0..area.height {
                        for x in 0..area.width {
                            buf[(x, y)].set_char(' ');
                        }
                    }
                    render_resume_picker_overlay(f, model, area);
                })
                .unwrap();
            screen_rows(&terminal)
        };

        for step in 0..30 {
            let selected = model
                .resume_picker()
                .unwrap()
                .selected_session_id()
                .expect("row selected");
            let rows = render(&mut model);
            let text = rows.join("\n");
            // 页头（三组维度 / 搜索行）与 footer 全程常显。
            let search = model.sheet.layout.search.expect("search stays pinned");
            assert!(
                rows[usize::from(search.y)].contains("搜索：输入关键词"),
                "{text}"
            );
            // 60×16 落在小屏 compact 排版：每个维度只显示生效值（未选档位
            // 收起以保住候选区），三组与当前值仍须常显。
            assert!(
                text.contains("当前项目")
                    && text.contains("当前工作树")
                    && text.contains("全部")
                    && text.contains("已归档"),
                "step {step}: 页头滤镜栏行滚出面板: {text}"
            );
            assert!(
                text.contains("↑↓选择"),
                "step {step}: footer 键位提示常显（窄窗折行也不得只钉末行）: {text}"
            );
            // 高亮行 = Enter 目标，逐帧一致。
            let highlighted: Vec<&String> = rows.iter().filter(|row| row.contains('▎')).collect();
            assert_eq!(
                highlighted.len(),
                1,
                "step {step}: 只能有一行带光标标记（折叠标记不用 ▎）: {rows:?}"
            );
            let index: usize = selected.trim_start_matches("session-row-").parse().unwrap();
            let label = format!("会话{index:02}");
            assert!(
                highlighted[0].contains(&label),
                "step {step}: 高亮行必须是 Enter 目标 {selected}: {:?}",
                highlighted[0]
            );
            model
                .resume_picker_mut()
                .unwrap()
                .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        }
        // 走到底之后继续按 ↓ 不环回：末行仍高亮、仍是 Enter 目标。
        assert_eq!(
            model
                .resume_picker()
                .unwrap()
                .selected_session_id()
                .as_deref(),
            Some("session-row-29"),
            "末行夹取（30 次 ↓ 后仍停在末行，不跳回顶部）"
        );
        let rows = render(&mut model);
        assert!(
            rows.iter()
                .any(|row| row.contains('▎') && row.contains("会话29")),
            "末行仍高亮可见: {rows:?}"
        );
        let action = model
            .resume_picker_mut()
            .unwrap()
            .handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .expect("Enter 必须携带末尾高亮行");
        assert_eq!(action.session_id.as_deref(), Some("session-row-29"));
    }
    /// 独立 （80×24）：一条会话在窄窗里折成 3–4 物理行，按
    /// 「光标首行贴窗口底」滚动时，选中行后面的 id/路径/时间会被钉住的 footer
    /// 裁掉，只剩标题 —— 用户看不出选的是哪条。视口改为按**整块**对齐后，整行
    /// 必须同屏可见（页头与 footer 仍钉住）。
    #[test]
    fn resume_picker_keeps_the_selected_row_readable_in_a_short_window() {
        let sessions: Vec<serde_json::Value> = (0..12)
            .map(|i| {
                serde_json::json!({
                    "sessionId": format!("session-probe-{i:03}-full-id"),
                    "title": format!("会话标题 {i}"),
                    "cwd": format!(
                        "/sample/demo/orca/workspaces/dsh-build/a-long-workspace-name/ws-{i:02}"
                    ),
                    "createdAt": 1_790_000_000_000i64 + i as i64 * 3_600_000,
                })
            })
            .collect();
        let mut model = TimelineModel::new();
        model.resume_picker =
            Some(ResumePicker::from_payload(&serde_json::json!({ "sessions": sessions })).unwrap());
        let area = Rect::new(0, 0, 80, 24);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let mut render = |model: &mut TimelineModel| {
            terminal
                .draw(|f| {
                    let buf = f.buffer_mut();
                    for y in 0..area.height {
                        for x in 0..area.width {
                            buf[(x, y)].set_char(' ');
                        }
                    }
                    render_resume_picker_overlay(f, model, area);
                })
                .unwrap();
            screen_rows(&terminal)
        };
        // 选到末行：这是「光标行贴着 footer」的最坏位置（12 条 × 3 物理行
        // = 36 行候选 > 18 行可用，必然滚动）。
        for _ in 0..11 {
            model
                .resume_picker_mut()
                .unwrap()
                .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        }
        let selected = model
            .resume_picker()
            .unwrap()
            .selected_session_id()
            .expect("row selected");
        let rows = render(&mut model);
        let text = rows.join("\n");
        assert!(text.contains("Esc关闭"), "footer 仍钉住: {rows:?}");
        assert!(
            text.contains("会话标题11"),
            "选中行的标题同屏可见（行内容按内宽裁剪，不再折成多条物理行）: {rows:?}"
        );
        // 打开快照序 + 裁剪后每行恰一条物理行：选中行整行贴 footer 之上可见，
        // 不再出现「只剩标题、路径/时间被 footer 裁掉」的形态。
        let highlighted: Vec<&String> = rows.iter().filter(|row| row.contains('▎')).collect();
        assert_eq!(highlighted.len(), 1, "只有一条高亮行: {rows:?}");
        assert!(
            highlighted[0].contains("会话标题11"),
            "高亮行就是 Enter 目标: {:?}",
            highlighted[0]
        );
        let _ = selected;
    }

    /// 用户（80×24 与 60×20 各证明一次）：从列表底部按 `↑`
    /// 时，只要所选行还没触及窗口顶，可见列表内容与窗口必须原样不动 —— 只有
    /// 高亮逐行上移；触及顶部后再按 `↑` 才上滚一行（且只滚一行）。窗口位置
    /// 是跨帧持久状态，不按光标重算。
    fn assert_reverse_scroll_keeps_the_window(area: Rect) {
        let sessions: Vec<serde_json::Value> = (0..30)
            .map(|i| {
                serde_json::json!({
                    "sessionId": format!("session-row-{i:02}"),
                    "title": format!("会话{i:02}"),
                })
            })
            .collect();
        let mut model = TimelineModel::new();
        model.resume_picker =
            Some(ResumePicker::from_payload(&serde_json::json!({ "sessions": sessions })).unwrap());
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let mut render = |model: &mut TimelineModel| {
            terminal
                .draw(|f| {
                    let buf = f.buffer_mut();
                    for y in 0..area.height {
                        for x in 0..area.width {
                            buf[(x, y)].set_char(' ');
                        }
                    }
                    render_resume_picker_overlay(f, model, area);
                })
                .unwrap();
            screen_rows(&terminal)
        };
        // 候选行 = 内区里的会话行；排除标题行、页头搜索提示与底栏图例
        // （它们也含「会话」字样）。
        let is_candidate = |row: &String| {
            row.starts_with('│')
                && row.contains("会话")
                && !row.contains("恢复会话")
                && !row.contains("子会话")
                && !row.contains("标题")
        };
        let window = |rows: &[String]| -> Vec<String> {
            rows.iter()
                .filter(|row| is_candidate(row))
                .map(|row| row.replace('▎', ""))
                .collect()
        };
        let highlight = |rows: &[String]| -> usize {
            rows.iter()
                .filter(|row| is_candidate(row))
                .position(|row| row.contains('▎'))
                .expect("exactly one highlighted row")
        };
        let press = |model: &mut TimelineModel, code: KeyCode| {
            model
                .resume_picker_mut()
                .unwrap()
                .handle_key(&KeyEvent::new(code, KeyModifiers::NONE));
        };
        for _ in 0..40 {
            press(&mut model, KeyCode::Down);
        }
        let rows = render(&mut model);
        let mut visible = window(&rows);
        let mut hi = highlight(&rows);
        assert!(visible.len() < 30, "the list must overflow at {area:?}");
        assert_eq!(
            hi,
            visible.len() - 1,
            "at the bottom the highlight sits on the last visible row: {rows:?}"
        );
        let mut steps = 0;
        while hi > 0 {
            press(&mut model, KeyCode::Up);
            let rows = render(&mut model);
            let next = window(&rows);
            assert_eq!(
                next, visible,
                "step {steps} ({area:?}): the window must not move before the cursor reaches its top: {rows:?}"
            );
            let next_hi = highlight(&rows);
            assert_eq!(next_hi + 1, hi, "step {steps}: highlight moves up one row");
            visible = next;
            hi = next_hi;
            steps += 1;
            assert!(steps < 64, "cursor must reach the window top");
        }
        press(&mut model, KeyCode::Up);
        let rows = render(&mut model);
        let scrolled = window(&rows);
        assert_ne!(scrolled, visible, "at the window top another ↑ scrolls");
        assert_eq!(highlight(&rows), 0, "cursor stays on the top row");
        assert_eq!(
            scrolled[1..]
                .iter()
                .map(|row| row.replace('▏', "│"))
                .collect::<Vec<_>>(),
            visible[..visible.len() - 1]
                .iter()
                .map(|row| row.replace('▏', "│"))
                .collect::<Vec<_>>(),
            "the window scrolls exactly one row, not a whole screen"
        );
        assert_ne!(scrolled[0], visible[0], "the window top moves up one row");
        // 点击映射跟着窗口走：每个绘制出来的候选物理行的命中 id 必须指向它
        // 显示的那条会话（换了窗口起点也不能串行）。
        let hit = model.resume_picker_hit().expect("hit geometry").clone();
        let mut mapped = 0;
        for (offset, row) in hit.rows.iter().enumerate() {
            if let crate::resume_picker::ResumeHitRow::Row(pos) = *row {
                let screen = rows[hit.inner.y as usize + offset].replace(' ', "");
                let label = format!("会话{pos:02}");
                assert!(
                    screen.contains(&label),
                    "hit row {pos} must be the row drawn at {offset}: {screen}"
                );
                mapped += 1;
            }
        }
        assert!(
            mapped >= visible.len(),
            "every drawn candidate row has a hit id"
        );
        // 点中最上面那条可见会话 → 光标即落在它上面（与键盘导航同一事实源）。
        let first_row = hit
            .rows
            .iter()
            .find_map(|row| match row {
                crate::resume_picker::ResumeHitRow::Row(pos) => Some(*pos),
                _ => None,
            })
            .expect("a clickable row");
        model
            .resume_picker_mut()
            .unwrap()
            .handle_click(Some(crate::resume_picker::ResumeHitRow::Row(first_row)));
        assert_eq!(
            model.resume_picker().unwrap().cursor,
            first_row,
            "click selects the row under the pointer"
        );
    }

    /// 窗口位置在滤镜与重推之间保持：底部窗口 → 未读滤镜（全部行仍是未读，
    /// 行表不变）→ 同寿重推（新 revision），窗口与光标都停在原处。
    #[test]
    fn resume_picker_keeps_the_window_across_filters_and_repush() {
        let sessions: Vec<serde_json::Value> = (0..30)
            .map(|i| {
                serde_json::json!({
                    "sessionId": format!("session-row-{i:02}"),
                    "title": format!("会话{i:02}"),
                    "unread": true,
                })
            })
            .collect();
        let area = Rect::new(0, 0, 60, 20);
        let mut model = TimelineModel::new();
        model.resume_picker = Some(
            ResumePicker::from_payload(&serde_json::json!({
                "sessions": sessions,
                "snapshotId": 5,
                "revision": 5,
            }))
            .unwrap(),
        );
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let mut render = |model: &mut TimelineModel| {
            terminal
                .draw(|f| {
                    let buf = f.buffer_mut();
                    for y in 0..area.height {
                        for x in 0..area.width {
                            buf[(x, y)].set_char(' ');
                        }
                    }
                    render_resume_picker_overlay(f, model, area);
                })
                .unwrap();
            screen_rows(&terminal)
        };
        // 窗口内容用命中几何（Row(pos) 序列）读取：它是绘制结果的权威映射，
        // 不受宽字符续格在测试缓冲里的残留影响。
        let window = |model: &TimelineModel| -> Vec<usize> {
            model
                .resume_picker_hit()
                .map(|hit| {
                    hit.rows
                        .iter()
                        .filter_map(|row| match row {
                            crate::resume_picker::ResumeHitRow::Row(pos) => Some(*pos),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let press = |model: &mut TimelineModel, code: KeyCode| {
            model
                .resume_picker_mut()
                .unwrap()
                .handle_key(&KeyEvent::new(code, KeyModifiers::NONE));
        };
        for _ in 0..40 {
            press(&mut model, KeyCode::Down);
        }
        render(&mut model);
        let bottom = window(&model);
        assert!(bottom.len() < 30, "must overflow");
        assert_eq!(bottom.last(), Some(&29), "window ends on the selected row");
        // 未读滤镜：所有行都是未读，行表不变 → 窗口与光标都不动。
        model
            .resume_picker_mut()
            .unwrap()
            .handle_key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        render(&mut model);
        assert_eq!(window(&model), bottom, "unread filter keeps the window");
        assert_eq!(model.resume_picker().unwrap().cursor, 29);
        model
            .resume_picker_mut()
            .unwrap()
            .handle_key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        render(&mut model);
        assert_eq!(window(&model), bottom, "filter round-trip keeps the window");
        // 同寿重推（新 revision、行表不变）：窗口不动。
        model
            .resume_picker_mut()
            .unwrap()
            .apply_payload(&serde_json::json!({
                "sessions": (0..30).map(|i| serde_json::json!({
                    "sessionId": format!("session-row-{i:02}"),
                    "title": format!("会话{i:02}"),
                    "unread": true,
                })).collect::<Vec<_>>(),
                "snapshotId": 5,
                "revision": 6,
            }));
        render(&mut model);
        assert_eq!(window(&model), bottom, "same-life repush keeps the window");
    }

    #[test]
    fn resume_picker_keeps_the_window_still_while_scrolling_up_at_80x24() {
        assert_reverse_scroll_keeps_the_window(Rect::new(0, 0, 80, 24));
    }

    #[test]
    fn resume_picker_keeps_the_window_still_while_scrolling_up_at_60x20() {
        assert_reverse_scroll_keeps_the_window(Rect::new(0, 0, 60, 20));
    }

    /// 用户：`/resume` 面板是**稳定居中浮窗** —— 宽度来自
    /// 终端尺寸（80% 底区，48..120 列），不再随内容顶满/收窄；面板矩形之间
    /// 的留白露出底层帧是预期（Grok 正常界面的浮窗形态），但面板覆盖区内
    /// 不得残留时间线滚动条列。
    #[test]
    fn resume_picker_centers_the_stable_island_and_covers_its_own_rect() {
        let mut model = TimelineModel::new();
        model.resume_picker = Some(
            ResumePicker::from_payload(&serde_json::json!({
                "sessions": [{ "sessionId": "session-a", "title": "会话甲" }]
            }))
            .unwrap(),
        );
        let area = Rect::new(0, 0, 60, 20);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|f| {
                let buf = f.buffer_mut();
                for y in 0..area.height {
                    for x in 0..area.width {
                        buf[(x, y)].set_char('█');
                    }
                }
                render_resume_picker_overlay(f, &mut model, area);
            })
            .unwrap();
        let panel = model.sheet.panel;
        assert_eq!(panel, model.sheet.layout.panel);
        assert!(panel.x > 0 && panel.right() < area.right());
        assert!(area.width - (panel.x * 2 + panel.width) <= 1);
        assert!(area.height - (panel.y * 2 + panel.height) <= 1);
        let rows = screen_rows(&terminal);
        let title_row = rows
            .iter()
            .find(|row| row.contains("恢复会话"))
            .expect("面板顶行");
        // `screen_rows` 会去掉空白格（CJK 续格/留白），按字符序列数左右
        // 留白列，而不是按显示列下标。
        let chars: Vec<char> = title_row.chars().collect();
        let left = chars.iter().take_while(|c| **c == '█').count();
        let right = chars.iter().rev().take_while(|c| **c == '█').count();
        assert_eq!(
            left, panel.x as usize,
            "左侧留白露出的底帧列数: {title_row:?}"
        );
        assert_eq!(
            right, panel.x as usize,
            "右侧留白露出的底帧列数: {title_row:?}"
        );
        assert_eq!(chars[left], '╭', "面板左边框落在居中位置: {title_row:?}");
        assert_eq!(
            chars[chars.len() - right - 1],
            '╮',
            "面板右边框落在居中位置: {title_row:?}"
        );
        // 面板自己画的每一行都不得带出底层残留列。
        let panel_rows: Vec<&String> = rows
            .iter()
            .filter(|row| row.contains('╭') || row.contains('│') || row.contains('╰'))
            .collect();
        assert!(
            panel_rows.iter().all(|row| {
                // 两侧留白本就是底帧的 `█`；面板矩形内部（边框到边框之间）
                // 不得残留。
                let chars: Vec<char> = row.chars().collect();
                let left = chars.iter().take_while(|c| **c == '█').count();
                let right = chars.iter().rev().take_while(|c| **c == '█').count();
                !chars[left..chars.len() - right].contains(&'█')
            }),
            "面板覆盖区内不得残留时间线滚动条列: {panel_rows:?}"
        );
        assert!(
            panel_rows.len() >= 8,
            "面板至少容纳边框 + 页头 + 候选区 + 底栏: {rows:?}"
        );
    }
}

#[cfg(test)]
mod r6_work_surface_overlay_tests {
    //! fresh- fixes +：work-surface 面板从浮层迁移为
    //! docked 行；本模块钉住 dock 几何与 Minimal 面边界。

    use super::*;
    use crate::terminal::Terminal;
    use ratatui::backend::TestBackend;

    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| {
                cell.symbol()
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>()
            })
            .collect()
    }

    fn todo_model_with_items(count: usize, status: &str) -> TimelineModel {
        let mut model = TimelineModel::new();
        let items: Vec<serde_json::Value> = (1..=count)
            .map(|i| serde_json::json!({ "content": format!("任务 {i}"), "status": status }))
            .collect();
        model.apply(&PresentationEvent::new(
            1,
            kind::TODO_WRITE,
            serde_json::json!({ "todos": items }),
        ));
        model
    }

    #[test]
    fn work_surface_overlays_never_render_in_minimal() {
        let mut model = todo_model_with_items(2, "pending");
        model.screen_mode = ScreenMode::Minimal;
        model.apply(
            &PresentationEvent::new(
                u32::MAX,
                kind::WORK_SURFACE_SNAPSHOT,
                serde_json::json!({
                    "sessionId": "parent", "generation": 1, "revision": 1, "initial": true,
                    "jobs": [{
                        "id": "job-1", "kind": "bash", "label": "sleep 5",
                        "status": "running", "origin": "tool", "owner": "parent", "scope": "current"
                    }],
                    "subagents": []
                }),
            )
            .with_control(true),
        );
        assert!(model.work_running_line(100).is_some());

        let area = Rect::new(0, 0, 100, 30);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|f| {
                let buf = f.buffer_mut();
                for y in 0..area.height {
                    for x in 0..area.width {
                        buf[(x, y)].set_char('X');
                    }
                }
                render_work_surface_overlays(f, &mut model, area);
            })
            .unwrap();
        let text = buffer_text(&terminal);
        assert!(
            text.chars().all(|character| character == 'X')
                && text.len() == usize::from(area.width) * usize::from(area.height),
            "a background job and a closed Todo leave the overlay buffer untouched"
        );
        assert!(!text.contains("Todo"), "no Todo modal in Minimal: {text}");
        assert!(!text.contains("Tasks"), "no Tasks modal in Minimal: {text}");
    }

    #[test]
    fn dock_height_caps_match_grok_min_of_content_and_fraction() {
        // 高度各自 min(上限, 内容)；15% 分数上限先于绝对上限绑定。
        // Todo：MAX 10（todo_pane.rs:185-188）；队列的短上限同源（历史 Tasks
        // 8 行上限已随停靠面板退役，只余 cap 函数本身的分档语义）。
        assert_eq!(
            pane_dock_cap(100, 10),
            10,
            "15% of 100 = 15 → absolute cap 10"
        );
        assert_eq!(pane_dock_cap(60, 10), 9, "15% of 60 = 9 binds before 10");
        assert_eq!(pane_dock_cap(40, 8), 6, "15% of 40 = 6 → tasks cap");
        assert_eq!(pane_dock_cap(4, 8), 1, "tiny view floors at 1 row");
    }

    #[test]
    fn fullscreen_todo_sheet_body_is_the_bounded_row_window() {
        // Stage 4: Todo no longer docks between the timeline and the composer.
        // `/todo` opens the ModalSheet; its body is the same bounded row window
        // (selection follows, widths stay inside the panel padding).
        let mut model = todo_model_with_items(3, "pending");
        model.open_todo_panel();
        assert!(model.todo_panel_open());
        assert!(model.todo_sheet_open());
        let rows = model.presentation_mut().todo_mut().dock_lines(10, 96, true);
        assert_eq!(rows.len(), 3, "the row window is min(content, height)");
        let rendered: Vec<String> = rows.iter().map(ToString::to_string).collect();
        assert!(
            rendered[0].contains("任务 1") && rendered[2].contains("任务 3"),
            "all three items render: {rendered:?}"
        );
        assert!(rows.iter().all(|line| line.width() <= 96));
    }
}

#[cfg(test)]
mod batch1_visual_tests {
    //! 视觉基础（目标规格 v1）锁定测试：palette 色映射、
    //! markdown 全要素着色、用户 `❯` 气泡、thinking 头后空行、composer 信息行。

    use super::*;
    use crate::theme::{ColorSupport, Palette};

    /// anstyle color → ratatui equivalent (terminal theme: named ANSI/Reset).
    fn color_of(c: anstyle::Color) -> Color {
        match c {
            anstyle::Color::Rgb(anstyle::RgbColor(r, g, b)) => Color::Rgb(r, g, b),
            anstyle::Color::Ansi256(anstyle::Ansi256Color(n)) => Color::Indexed(n),
            anstyle::Color::Ansi(anstyle::AnsiColor::Black) => Color::Black,
            anstyle::Color::Ansi(anstyle::AnsiColor::Red) => Color::Red,
            anstyle::Color::Ansi(anstyle::AnsiColor::Green) => Color::Green,
            anstyle::Color::Ansi(anstyle::AnsiColor::Yellow) => Color::Yellow,
            anstyle::Color::Ansi(anstyle::AnsiColor::Blue) => Color::Blue,
            anstyle::Color::Ansi(anstyle::AnsiColor::Magenta) => Color::Magenta,
            anstyle::Color::Ansi(anstyle::AnsiColor::Cyan) => Color::Cyan,
            anstyle::Color::Ansi(anstyle::AnsiColor::White) => Color::Gray,
            anstyle::Color::Ansi(anstyle::AnsiColor::BrightBlack) => Color::DarkGray,
            anstyle::Color::Ansi(anstyle::AnsiColor::BrightRed) => Color::LightRed,
            anstyle::Color::Ansi(anstyle::AnsiColor::BrightGreen) => Color::LightGreen,
            anstyle::Color::Ansi(anstyle::AnsiColor::BrightYellow) => Color::LightYellow,
            anstyle::Color::Ansi(anstyle::AnsiColor::BrightBlue) => Color::LightBlue,
            anstyle::Color::Ansi(anstyle::AnsiColor::BrightMagenta) => Color::LightMagenta,
            anstyle::Color::Ansi(anstyle::AnsiColor::BrightCyan) => Color::LightCyan,
            anstyle::Color::Ansi(anstyle::AnsiColor::BrightWhite) => Color::White,
        }
    }

    fn fg_of(style: &anstyle::Style) -> Color {
        color_of(style.get_fg_color().expect("style must carry a fg color"))
    }

    fn has_bold(style: &anstyle::Style) -> bool {
        style.get_effects().contains(anstyle::Effects::BOLD)
    }

    /// Terminal theme: headings carry hierarchy with weight/underline, not
    /// color; body and muted copy inherit the terminal default.
    #[test]
    fn md_style_resolves_terminal_roles() {
        let p = crate::theme::palette();
        let s = md_style();
        if crate::theme::color_support() == ColorSupport::Mono {
            assert!(s.inline_code_inner.get_fg_color().is_none());
            assert!(s.link_text.get_fg_color().is_none());
            return;
        }
        for i in 0..6 {
            assert!(
                s.heading_inner[i].get_fg_color().is_some(),
                "h{} carries the active theme foreground",
                i + 1
            );
            assert!(has_bold(&s.heading_inner[i]), "h{} is bold", i + 1);
            assert!(
                s.heading_outer[i]
                    .get_effects()
                    .contains(anstyle::Effects::HIDDEN),
                "h{} marker hidden",
                i + 1
            );
        }
        assert!(
            s.heading_inner[0]
                .get_effects()
                .contains(anstyle::Effects::UNDERLINE),
            "h1 is underlined like Grok terminal"
        );
        assert_eq!(fg_of(&s.inline_code_inner), p.md_code);
        assert!(has_bold(&s.inline_code_inner));
        assert_eq!(
            s.code_background.get_bg_color().map(color_of),
            Some(p.md_code_bg)
        );
        assert_eq!(fg_of(&s.code_untagged), p.md_text);
        assert_eq!(fg_of(&s.text), p.md_text);
        assert_eq!(fg_of(&s.strong_inner), p.md_text);
        assert_eq!(fg_of(&s.emphasis_inner), p.md_text);
        assert!(
            s.blockquote_outer
                .get_effects()
                .contains(anstyle::Effects::DIMMED)
        );
        assert_eq!(fg_of(&s.list_item), p.md_muted);
        assert_eq!(fg_of(&s.rule), p.md_muted);
        assert_eq!(fg_of(&s.link_text), p.link_fg);
        assert!(
            s.link_text
                .get_effects()
                .contains(anstyle::Effects::UNDERLINE)
        );
        assert_eq!(fg_of(&s.link_url), p.md_muted);
    }

    #[test]
    fn md_style_changes_with_the_theme() {
        let before = md_style();
        let _override = crate::theme::ThemeOverride::new(crate::theme::ThemeId::Gruvbox);
        let after = md_style();
        if crate::theme::color_support() >= ColorSupport::Ansi256 {
            assert_ne!(before.inline_code_inner, after.inline_code_inner);
        }
    }

    #[test]
    fn user_bubble_rows_keep_their_shape_across_color_depths() {
        let p = crate::theme::palette();
        let level = crate::theme::color_support();
        let background = (level >= ColorSupport::Ansi256).then_some(p.surface);
        let (accent, body) = (p.accent_user, p.text_primary);
        let rows = render_user_bubble_rows("第一行\nsecond", 40, 0);
        assert_eq!(rows.len(), 2, "one row per logical line: {rows:?}");
        let first = &rows[0];
        let arrow = crate::theme::glyph(|glyphs| &glyphs.prompt_arrow);
        assert_eq!(first.spans[0].content, format!("{arrow} "));
        assert_eq!(first.spans[0].style.fg, Some(accent));
        assert!(first.spans[0].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(first.spans[1].style.fg, Some(body));
        assert!(first.spans[1].style.add_modifier.contains(Modifier::BOLD));
        for span in rows.iter().flat_map(|row| &row.spans) {
            assert_eq!(span.style.bg, background);
        }
        assert_eq!(first.spans[1].content, "第一行");
        let w: usize = first
            .spans
            .iter()
            .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
            .sum();
        assert_eq!(w, 40, "row is padded to the terminal width");
        let second = &rows[1];
        assert_eq!(second.spans[0].content, "  ");
        assert_eq!(second.spans[1].content, "second");
    }

    /// §3b 时间戳预留：first_row_reserve 让首行 band 止步于预留区。
    #[test]
    fn user_bubble_first_row_reserve_keeps_room() {
        let rows = render_user_bubble_rows("x", 40, 12);
        let used: usize = rows[0]
            .spans
            .iter()
            .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
            .sum();
        assert_eq!(used, 40 - 12, "reserve left unfilled");
    }

    /// the collapsed prompt stops wrapping at the cap
    /// (Grok's `max_lines` is checked inside the wrap loop), so the hidden
    /// tail is never wrapped/allocated, and the last visible row marks it.
    #[test]
    fn limited_user_bubble_stops_at_the_cap_and_marks_more_content() {
        let text = (0..500)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let rows = render_user_bubble_rows_limited(&text, 40, 0, Some(3));
        assert_eq!(rows.len(), 3);
        assert!(
            rows[2].to_string().trim_end().ends_with('…'),
            "the capped row advertises the hidden tail: {}",
            rows[2]
        );
        assert!(
            !rows.iter().any(|row| row.to_string().contains("line 400")),
            "no row past the cap is produced"
        );
        let full = render_user_bubble_rows(&text, 40, 0);
        assert!(full.iter().any(|row| row.to_string().contains("line 499")));
        let exact = render_user_bubble_rows_limited("a\nb\nc", 40, 0, Some(3));
        assert_eq!(exact.len(), 3);
        assert!(
            !exact[2].to_string().contains('…'),
            "no ellipsis when the content exactly fits"
        );
        // A single enormous pasted line is cut at the wrap budget before the
        // rest is ever wrapped; the hidden tail marker is never produced.
        let huge = format!("{}TAIL", "x".repeat(100_000));
        let capped = render_user_bubble_rows_limited(&huge, 40, 0, Some(3));
        assert_eq!(capped.len(), 3);
        assert!(capped[2].to_string().trim_end().ends_with('…'));
        assert!(
            !capped.iter().any(|row| row.to_string().contains("TAIL")),
            "the hidden tail is never allocated into a row"
        );
    }

    /// §3b/§3c：Minimal 用户提交 = [空行, 气泡行, 空行]（vpad 上下各 1 行，
    /// 兼作回合边界留白）。
    #[test]
    fn minimal_user_commit_is_vpad_bubble_vpad() {
        let mut model = TimelineModel::new();
        model.apply(
            &PresentationEvent::new(
                u32::MAX,
                "screen_mode",
                serde_json::json!({"mode": "minimal"}),
            )
            .with_control(true),
        );
        model.apply(&PresentationEvent::new(
            1,
            kind::USER_MESSAGE,
            serde_json::json!({"content": "hi"}),
        ));
        let commits = model.take_commits(80);
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].kind, CommittedKind::User);
        assert_eq!(commits[0].lines.len(), 3);
        assert!(commits[0].lines[0].spans.is_empty(), "vpad top");
        assert_eq!(commits[0].lines[1].spans[0].content, "❯ ");
        assert!(commits[0].lines[2].spans.is_empty(), "vpad bottom");
    }

    /// §3c：thinking 头行后强制 1 空行（提交块与 live tail 两路）。
    #[test]
    fn thinking_header_is_followed_by_a_blank_line() {
        let committed =
            render_thinking_commit(&[Line::from(Span::raw("reasoning line"))], 80, false);
        assert_eq!(committed[0].to_string(), "▾ Thinking");
        assert_eq!(committed[1].to_string(), "", "forced blank after header");
        assert_eq!(committed[2].to_string(), "reasoning line");
    }

    /// committed thinking 正文使用专用可读次色，而不是
    /// 终端 DIM；语义 span（如行内代码）保留自己的颜色，头行仍是 gray+bold。
    #[test]
    fn committed_thinking_body_uses_the_terminal_role_with_dim() {
        let p = Palette::at(ColorSupport::detect());
        let body_line = Line::from(vec![
            Span::styled("reasoning line ", Style::default().fg(p.md_text)),
            Span::styled("code", Style::default().fg(p.md_code)),
        ]);
        let committed = render_thinking_commit(&[body_line], 80, false);
        let body = committed
            .iter()
            .find(|line| line.to_string().contains("reasoning line"))
            .expect("thinking body line");
        let plain = body
            .spans
            .iter()
            .find(|span| span.content.contains("reasoning line"))
            .expect("plain body span");
        assert_eq!(plain.style.fg, Some(p.thinking));
        assert_eq!(
            plain
                .style
                .add_modifier
                .contains(ratatui::style::Modifier::DIM),
            ColorSupport::detect() == ColorSupport::Ansi16
        );
        // Mono collapses every readable role to Gray, so adjacent body and
        // semantic spans may merge; only assert the distinct semantic color
        // when the palette actually gives one (TrueColor/256/16-color).
        if p.md_code != p.md_text {
            let code = body
                .spans
                .iter()
                .find(|span| span.content == "code")
                .expect("semantic span keeps its own role");
            assert_eq!(code.style.fg, Some(p.md_code));
        } else {
            assert!(
                body.to_string().contains("code"),
                "collapsed Mono span still carries the semantic text"
            );
        }
        // An unstyled span (the 16/Mono Markdown path emits no explicit fg)
        // also resolves to the thinking role instead of staying terminal-default.
        let unstyled =
            render_thinking_commit(&[Line::from(Span::raw("unstyled reasoning"))], 80, false);
        let span = unstyled
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.contains("unstyled reasoning"))
            .expect("unstyled body span");
        assert_eq!(span.style.fg, Some(p.thinking));
    }

    /// 真实 `md_style` 输出在 16/Mono 没有命名前景，
    /// `thinking_span` 会把 thinking 的正文与语义 span 一并映射为 thinking
    /// Gray；assistant Markdown 才走 md_style 的终端默认回退。旧的显式
    /// `fg(p.md_code)` 测试没有覆盖这条真实路径。
    #[test]
    fn real_md_style_thinking_semantic_span_follows_the_thinking_role() {
        let level = ColorSupport::detect();
        let p = Palette::at(level);
        let rendered = crate::tui::widgets::render_full_markdown(
            "plain `code` reasoning",
            crate::tui::widgets::theme(),
        );
        let committed = render_thinking_commit(&rendered, 80, false);
        let code = committed
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.contains("code"))
            .expect("thinking code span");
        assert_eq!(
            code.style
                .add_modifier
                .contains(ratatui::style::Modifier::DIM),
            level == ColorSupport::Ansi16
        );
        assert!(code.style.add_modifier.contains(Modifier::BOLD));
        match level {
            ColorSupport::TrueColor | ColorSupport::Ansi256 => {
                assert_eq!(
                    code.style.fg,
                    Some(p.md_code),
                    "semantic code keeps its accent at controlled depths"
                );
            }
            ColorSupport::Ansi16 => {
                assert_eq!(
                    code.style.fg,
                    Some(p.md_code),
                    "16-color keeps the named ANSI semantic accent"
                );
                assert_ne!(p.thinking, p.md_code);
            }
            ColorSupport::Mono => {
                assert_eq!(code.style.fg, Some(p.thinking), "Mono thinking is Gray");
            }
        }
        let plain = committed
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.contains("plain"))
            .expect("thinking plain span");
        assert_eq!(plain.style.fg, Some(p.thinking));
    }

    /// `/transcript` 的 thinking 正文也使用同一专用
    /// 角色，而不是退回 gray；头行仍由既有 dim 样式承担。
    #[test]
    fn transcript_thinking_uses_the_terminal_role_with_dim() {
        let p = Palette::at(ColorSupport::detect());
        let mut model = TimelineModel::new();
        model.apply(&PresentationEvent::new(
            1,
            "assistant_message",
            serde_json::json!({ "content": "answer", "thinking": "transcript reasoning" }),
        ));
        let lines = model.session_transcript_lines(80);
        let span = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.contains("transcript reasoning"))
            .expect("transcript thinking body");
        assert_eq!(span.style.fg, Some(p.thinking));
        assert_eq!(
            span.style
                .add_modifier
                .contains(ratatui::style::Modifier::DIM),
            ColorSupport::detect() != ColorSupport::Mono
        );
    }

    /// §3d：底边框信息行 =「模型名(effort) · 权限旗标」，值缺失逐项降级。
    #[test]
    fn composer_info_line_joins_model_effort_and_flag() {
        let mut model = TimelineModel::new();
        model.apply(
            &PresentationEvent::new(
                1,
                kind::STATUS_SNAPSHOT,
                serde_json::json!({
                    "revision": 1,
                    "values": {
                        "model": "deepseek-chat",
                        "reasoningEffort": "high",
                        "permissionSandbox": "workspace-write",
                    },
                }),
            )
            .with_control(true),
        );
        let text: String = model
            .composer_info_spans(120)
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(text, "工作区修改 · deepseek-chat · high");

        // 缺 effort/权限：只剩模型名；全缺：空（不渲染信息行）。
        let mut bare = TimelineModel::new();
        bare.apply(
            &PresentationEvent::new(
                1,
                kind::STATUS_SNAPSHOT,
                serde_json::json!({"revision": 1, "values": {"model": "m"}}),
            )
            .with_control(true),
        );
        let text: String = bare
            .composer_info_spans(120)
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(text, "m");
        let bare_text: String = TimelineModel::new()
            .composer_info_spans(120)
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(bare_text, "");
    }

    #[test]
    fn composer_permission_names_the_effective_sandbox() {
        let mut model = TimelineModel::new();
        model.apply(
            &PresentationEvent::new(
                1,
                kind::STATUS_SNAPSHOT,
                serde_json::json!({
                    "revision": 1,
                    "values": {
                        "model": "deepseek-chat",
                        "permission": "自动审查",
                        "permissionSandbox": "danger-full-access",
                    },
                }),
            )
            .with_control(true),
        );
        let text: String = model
            .composer_info_spans(120)
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(text, "完全权限 · deepseek-chat");
        let spans = model.composer_info_spans(120);
        assert_eq!(spans[0].style.fg, Some(crate::theme::palette().warning));
        assert_eq!(spans[0].style.bg, None);

        // Older snapshots provide just the sandbox.

        let mut legacy = TimelineModel::new();
        legacy.apply(
            &PresentationEvent::new(
                1,
                kind::STATUS_SNAPSHOT,
                serde_json::json!({
                    "revision": 1,
                    "values": {"permissionSandbox": "read-only"},
                }),
            )
            .with_control(true),
        );
        let text: String = legacy
            .composer_info_spans(120)
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(text, "仅可查看");
    }

    /// §3d：composer 高度 = 边框 2 行 + 自适应呼吸留白 + 编辑行数（多行逐行
    /// 增高、clamp 上限）。 的自适应留白取代旧的固定
    /// 3 行合同：常规窗口 border + blank + edit + blank + border，紧凑档只留
    /// 顶部，chrome-free 才回到 3 行下限。
    /// 半屏上限按整块（含边框与留白）计。
    /// （supersede）：browse 冻结解除 —— 高度内容驱动，多行历史
    /// 条目回填即完整呈现。
    #[test]
    fn composer_rows_grow_per_line_and_clamp() {
        let mut textarea = TextArea::new();
        // 阶段 1：极简 3 行输入框（顶线 + 编辑行 + 底信息行，无框内废空行）。
        assert_eq!(
            composer_rows_bounded(&textarea, 60, 24),
            3,
            "normal: top hairline + 1 edit + bottom info row"
        );
        assert_eq!(
            composer_rows_bounded(&textarea, 60, 20),
            3,
            "compact: 3 rows"
        );
        assert_eq!(
            composer_rows_bounded(&textarea, 60, 16),
            3,
            "chrome-free floor: 3 rows"
        );
        textarea.set_text("one\ntwo\nthree");
        assert_eq!(
            composer_rows_bounded(&textarea, 60, 24),
            5,
            "3 edit rows + top hairline + bottom info row"
        );
        // clamp：编辑行封顶在整块半屏预算扣除顶线与底信息行之后。
        textarea.set_text("l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10");
        assert_eq!(
            composer_rows_bounded(&textarea, 60, 24),
            12,
            "24-row half-screen cap = 10 edit rows + 2 chrome rows"
        );
        assert_eq!(
            composer_rows_bounded(&textarea, 60, 20),
            10,
            "20-row half-screen cap = 8 edit rows + 2 chrome rows"
        );
        // 半屏上限：40 高终端 → 编辑行 = 40/2 − 2 = 18；矮终端保底 1。
        assert_eq!(composer_edit_cap(40), 18);
        assert_eq!(composer_edit_cap(6), 1);
        assert_eq!(composer_edit_cap(20), 8);
    }

    #[test]
    fn stash_placeholder_shows_in_both_languages_while_busy() {
        use crate::i18n::{Locale, set_locale};

        let shared = SharedState::new();
        let mut editor = TextArea::new();
        let mut model = TimelineModel::new();
        editor.set_text("draft to stash");
        handle_key(
            &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            &shared,
            &mut editor,
            &mut model,
        );
        model.apply(&PresentationEvent::new(
            1,
            "turn",
            serde_json::json!({"turn": 1}),
        ));
        assert!(model.agent_busy());
        for (locale, hint) in [
            (Locale::Zh, "当前有暂存草稿 · 按 Ctrl+S 找回"),
            (Locale::En, "Stashed draft available · Ctrl+S to restore"),
        ] {
            set_locale(locale);
            let frame = rendered_text(&mut model, &mut editor, 100, 35);
            let without_spaces = |text: &str| text.replace(' ', "");
            assert!(
                without_spaces(&frame).contains(&without_spaces(hint)),
                "{frame}"
            );
        }
        set_locale(Locale::Zh);
    }

    /// 多行历史条目 ↑ 回填后，browse 激活期间的
    /// 真实帧必须完整呈现全部行（旧 冻结视口把多行裁成一行），且
    /// 回填光标落文末（grok populate_prompt_from_history 的 set_text +
    /// set_cursor(len) 同门）。
    #[test]
    fn up_recall_multiline_entry_renders_in_full_during_browse() {
        use crate::terminal::Terminal;
        use ratatui::backend::{Backend, WindowSize};
        use ratatui::buffer::Cell;

        let shared = SharedState::new();
        let mut textarea = TextArea::new();
        let mut model = TimelineModel::new();
        let two_line = "甲第一行\n乙第二行";
        textarea.set_text(two_line);
        handle_key(
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        model.apply(&PresentationEvent::new(
            1,
            "user_message",
            serde_json::json!({ "content": two_line }),
        ));
        assert_eq!(
            model.prompt_history().last(),
            Some(&two_line.to_string()),
            "precondition: the multi-line entry is stored in full"
        );

        handle_key(
            &KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(model.history_browsing());
        assert_eq!(textarea.text(), two_line);
        assert_eq!(textarea.cursor(), two_line.len(), "回填光标落文末");

        // TestBackend 不实现 io::Write（render_frame 的 bound），用最小持久
        // 缓冲后端（batch2_work_surfaces FrameBackend 同款收窄版）。
        struct FrameBuf {
            buf: ratatui::buffer::Buffer,
        }
        impl FrameBuf {
            fn text(&self) -> String {
                self.buf
                    .content()
                    .iter()
                    .map(|cell| {
                        cell.symbol()
                            .chars()
                            .filter(|c| !c.is_whitespace())
                            .collect::<String>()
                    })
                    .collect()
            }
        }
        #[cfg(feature = "scrolling-regions")]
        fn scroll_region(
            buf: &mut ratatui::buffer::Buffer,
            region: std::ops::Range<u16>,
            n: u16,
            down: bool,
        ) {
            let width = buf.area.width as usize;
            let start = (width * region.start.min(buf.area.height) as usize).min(buf.content.len());
            let end = (width * region.end.min(buf.area.height) as usize).min(buf.content.len());
            let cells = width * n as usize;
            if end <= start {
                return;
            }
            if cells >= end - start {
                for cell in &mut buf.content[start..end] {
                    *cell = ratatui::buffer::Cell::default();
                }
            } else if down {
                buf.content[start..end].rotate_right(cells);
                for cell in &mut buf.content[start..start + cells] {
                    *cell = ratatui::buffer::Cell::default();
                }
            } else {
                buf.content[start..end].rotate_left(cells);
                for cell in &mut buf.content[end - cells..end] {
                    *cell = ratatui::buffer::Cell::default();
                }
            }
        }
        impl Backend for FrameBuf {
            type Error = std::io::Error;

            #[cfg(feature = "scrolling-regions")]
            fn scroll_region_up(
                &mut self,
                region: std::ops::Range<u16>,
                n: u16,
            ) -> std::io::Result<()> {
                scroll_region(&mut self.buf, region, n, false);
                Ok(())
            }
            #[cfg(feature = "scrolling-regions")]
            fn scroll_region_down(
                &mut self,
                region: std::ops::Range<u16>,
                n: u16,
            ) -> std::io::Result<()> {
                scroll_region(&mut self.buf, region, n, true);
                Ok(())
            }
            fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
            where
                I: Iterator<Item = (u16, u16, &'a Cell)>,
            {
                for (x, y, cell) in content {
                    if x < self.buf.area.width && y < self.buf.area.height {
                        self.buf[(x, y)] = cell.clone();
                    }
                }
                Ok(())
            }
            fn hide_cursor(&mut self) -> std::io::Result<()> {
                Ok(())
            }
            fn show_cursor(&mut self) -> std::io::Result<()> {
                Ok(())
            }
            fn get_cursor_position(&mut self) -> std::io::Result<ratatui::layout::Position> {
                Ok(ratatui::layout::Position::ORIGIN)
            }
            fn set_cursor_position<P: Into<ratatui::layout::Position>>(
                &mut self,
                _p: P,
            ) -> std::io::Result<()> {
                Ok(())
            }
            fn size(&self) -> std::io::Result<ratatui::layout::Size> {
                Ok(self.buf.area.as_size())
            }
            fn window_size(&mut self) -> std::io::Result<WindowSize> {
                Ok(WindowSize {
                    columns_rows: self.buf.area.as_size(),
                    pixels: ratatui::layout::Size::new(0, 0),
                })
            }
            fn clear(&mut self) -> std::io::Result<()> {
                Ok(())
            }
            fn clear_region(&mut self, area: ClearType) -> std::io::Result<()> {
                match area {
                    ClearType::All => self.clear(),
                    _ => Err(std::io::Error::other(format!(
                        "clear_type [{area:?}] not supported with this backend"
                    ))),
                }
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        impl std::io::Write for FrameBuf {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let backend = FrameBuf {
            buf: ratatui::buffer::Buffer::empty(Rect::new(0, 0, 100, 30)),
        };
        let mut terminal = Terminal::new(backend).unwrap();
        let mut state = TextAreaState::default();
        render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
        let text = terminal.backend().text();
        assert!(text.contains("甲第一行"), "first line visible: {text}");
        assert!(
            text.contains("乙第二行"),
            "second line visible during browse: {text}"
        );
    }
}

#[cfg(test)]
mod jump_fixed_controls_tests {
    use super::*;
    use crate::fullscreen::TurnOutcome;
    use crate::jump_picker::{JumpPicker, JumpRow};
    use crate::terminal::Terminal;
    use ratatui::backend::TestBackend;

    fn jump_guard(model: &mut TimelineModel) {
        model.apply(&PresentationEvent::new(
            1,
            kind::TURN,
            serde_json::json!({"turn": 1}),
        ));
        model.apply(&PresentationEvent::new(
            2,
            kind::USER_MESSAGE,
            serde_json::json!({"content": "q1"}),
        ));
        model.apply(&PresentationEvent::new(
            3,
            kind::TURN,
            serde_json::json!({
                "turn": 1, "reason": {"kind": "completed"}
            }),
        ));
        model.apply(
            &PresentationEvent::new(u32::MAX, kind::JUMP_PICKER, serde_json::json!({}))
                .with_control(true),
        );
        assert!(!model.jump_picker_open());
    }

    fn visible_words(screen: &str) -> String {
        screen
            .split_whitespace()
            .filter(|word| !matches!(*word, "│" | "▍"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn jump_guard_rejects_minimal_and_single_turn_with_visible_reasons() {
        let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
        for (mode, reason) in [
            (ScreenMode::Minimal, k::NOTICE_JUMP_FULLSCREEN),
            (ScreenMode::Fullscreen, k::NOTICE_JUMP_NEEDS_TURNS),
        ] {
            let mut model = TimelineModel::new();
            model.screen_mode = mode;
            jump_guard(&mut model);
            let screen = rendered_text(&mut model, &mut TextArea::new(), 100, 30);
            assert!(visible_words(&screen).contains(tr(reason)), "{screen}");
        }
    }

    #[test]
    fn reset_session_clears_visible_feedback_and_pending_timeline_write() {
        let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
        let mut model = TimelineModel::new();
        let toggle = PresentationEvent::new(u32::MAX, kind::TIMELINE_TOGGLE, serde_json::json!({}))
            .with_control(true);
        model.apply(&toggle);
        assert!(model.take_pending_timeline_action().is_some());
        model.apply(&toggle);

        model.screen_mode = ScreenMode::Minimal;
        jump_guard(&mut model);
        let mut editor = TextArea::new();
        let reason = tr(k::NOTICE_JUMP_FULLSCREEN);
        let before = rendered_text(&mut model, &mut editor, 100, 30);
        assert!(visible_words(&before).contains(reason), "{before}");

        model.reset_session_projection();
        let after = rendered_text(&mut model, &mut editor, 100, 30);
        assert!(!visible_words(&after).contains(reason), "{after}");
        assert!(model.take_pending_timeline_action().is_none());
        assert!(!model.fullscreen().show_timeline());
    }

    #[test]
    fn long_jump_keeps_selection_and_help_visible() {
        for (width, height) in [(100, 30), (40, 12)] {
            let mut model = TimelineModel::new();
            model.jump_picker = Some(JumpPicker::open(
                (1..=80)
                    .map(|turn| JumpRow {
                        turn,
                        label: format!("question {turn}"),
                        outcome: TurnOutcome::Success,
                    })
                    .collect(),
                Some(80),
            ));
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| render_jump_picker_overlay(frame, &mut model, frame.area()))
                .unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            let compact: String = text
                .chars()
                .filter(|c| !c.is_whitespace() && *c != '│')
                .collect();
            let footer: String = tr(k::JUMP_FOOTER)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            assert!(
                compact.contains(&footer),
                "{width}x{height}: missing footer: {compact}"
            );
            assert!(compact.contains("80"), "selected turn stays visible");
            assert!(
                !compact.contains("跳转目标") && !compact.contains("请输入存在"),
                "S4 picker has no numeric target/validation row: {compact}"
            );
        }
    }
}

#[cfg(test)]
mod c5_job_output_minimal_skip {
    //! （job-output 通知档）Minimal 回放跳过的直接断言：JobOutput 节点
    //! （seq = 控制哨兵 u32::MAX）不进 `minimal_replay_blocks` —— 回放必然
    //! 重印，Minimal 的 job 可见性由 Tasks 摘要行承担（记录在案的诚实降
    //! 级）。`minimal_replay_blocks` 是 pub(crate)，故此断言放在 crate 内。

    use super::*;
    use crate::dto::{PresentationEvent, kind};

    #[test]
    fn job_output_nodes_never_enter_minimal_replay_blocks() {
        let mut model = TimelineModel::new();
        // A durable user message: replay must still carry it.
        model.apply(&PresentationEvent::new(
            7,
            kind::USER_MESSAGE,
            serde_json::json!("hello"),
        ));
        // A job_output control batch: Fullscreen folds it; Minimal replay must
        // skip it entirely (no duplicated print on Fullscreen→Minimal switch).
        // a batch joins its durable registration; without one it is
        // buffered (a missing relation is not proof of an independent
        // execution), so the fixture registers the real job first.
        model.apply(&PresentationEvent::new(
            8,
            kind::JOB_REGISTERED,
            serde_json::json!({
                "jobId": "bash-1",
                "owner": "parent",
                "kind": "bash",
                "label": "echo marker-c5-replay",
                "startedAt": 1000,
            }),
        ));
        model.apply(
            &PresentationEvent::new(
                u32::MAX,
                kind::JOB_OUTPUT,
                serde_json::json!({
                    "sessionId": "parent",
                    "generation": 1,
                    "jobId": "bash-1",
                    "jobKind": "bash",
                    "jobLabel": "echo marker-c5-replay",
                    "chunks": [{ "at": 0, "text": "marker-c5-replay\n", "channel": "stdout" }],
                    "fromTotal": 0,
                    "toTotal": 19,
                    "channels": ["stdout"],
                }),
            )
            .with_control(true),
        );
        assert!(
            model
                .fullscreen()
                .nodes()
                .iter()
                .any(|node| node.kind == crate::fullscreen::FullscreenNodeKind::JobOutput),
            "Fullscreen folds the batch (precondition)"
        );
        let blocks = model.fullscreen().minimal_replay_blocks();
        let rendered = blocks
            .iter()
            .map(|(_, block)| match block {
                crate::fullscreen::MinimalReplayBlock::User { text }
                | crate::fullscreen::MinimalReplayBlock::Thinking { markdown: text }
                | crate::fullscreen::MinimalReplayBlock::Assistant { content: text }
                | crate::fullscreen::MinimalReplayBlock::Marker { text }
                | crate::fullscreen::MinimalReplayBlock::Error { text, .. } => text.clone(),
                crate::fullscreen::MinimalReplayBlock::Tool { name, .. } => name.clone(),
                crate::fullscreen::MinimalReplayBlock::Generic { title, body }
                | crate::fullscreen::MinimalReplayBlock::Shell { title, body, .. } => {
                    format!("{title} {}", body.clone().unwrap_or_default())
                }
                crate::fullscreen::MinimalReplayBlock::Info { label, body, .. } => {
                    format!("{label} {}", body.clone().unwrap_or_default())
                }
                crate::fullscreen::MinimalReplayBlock::Step { number } => number.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("hello"),
            "durable history still replays: {rendered}"
        );
        assert!(
            !rendered.contains("marker-c5-replay") && !rendered.contains("echo marker-c5-replay"),
            "JobOutput never enters Minimal replay: {rendered}"
        );
    }
}

#[cfg(test)]
mod batch1_todo_text_viewer_tests {
    use super::*;
    use crate::work_surfaces::TodoItem;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn focused_todo(body: &str) -> TimelineModel {
        let mut model = TimelineModel::new();
        model.presentation_mut().todo_mut().apply(vec![
            TodoItem {
                content: "已完成".into(),
                status: "completed".into(),
            },
            TodoItem {
                content: body.into(),
                status: "pending".into(),
            },
        ]);
        model.presentation_mut().todo_mut().open_and_focus();
        model.presentation_mut().todo_mut().move_selected(1);
        model
    }

    fn hint(model: &TimelineModel) -> String {
        model
            .shortcuts_line(true)
            .map(|line| line.spans.iter().map(|s| s.content.as_ref()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn todo_enter_keeps_full_cjk_text_and_returns_to_same_panel_selection() {
        let body = "完整中文任务内容".repeat(100);
        let mut model = focused_todo(&body);
        let shared = SharedState::new();
        let mut textarea = TextArea::new();
        textarea.set_text("draft");
        // Stage 4: the sheet body is the bounded row window (the footer row is
        // painted by the shared sheet chrome, so the dock call gets the rows).
        model.presentation_mut().todo_mut().dock_lines(10, 22, true);
        assert_eq!(
            model.presentation().todo().selected_text(),
            Some(body.as_str())
        );
        let selected = model.presentation().todo().selected();
        let timeline_focus = model.presentation().focus();
        for close in [KeyCode::Esc, KeyCode::Enter] {
            handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
            let viewer = model.presentation().viewer().unwrap();
            assert!(viewer.detached);
            assert_eq!(
                model.presentation().viewer_copy_text().as_deref(),
                Some(body.as_str())
            );
            model.presentation_mut().viewer_lines(30, 20);
            handle_key(&key(KeyCode::PageDown), &shared, &mut textarea, &mut model);
            assert!(model.presentation().viewer().unwrap().scroll() > 0);
            handle_key(&key(KeyCode::Char('h')), &shared, &mut textarea, &mut model);
            handle_key(&key(KeyCode::Char('r')), &shared, &mut textarea, &mut model);
            assert_eq!(model.presentation().todo().visible_items().len(), 2);
            assert_eq!(
                model.presentation().viewer_copy_text().as_deref(),
                Some(body.as_str())
            );
            handle_key(&key(close), &shared, &mut textarea, &mut model);
            assert!(model.presentation().viewer().is_none());
            assert!(model.todo_focused());
            assert_eq!(model.presentation().todo().selected(), selected);
            assert_eq!(model.presentation().focus(), timeline_focus);
            assert_eq!(textarea.text(), "draft");
        }
        assert!(shared.sink.lock().unwrap().drain().is_empty());
    }

    #[test]
    fn todo_hint_tracks_rendered_truncation_and_enter_is_available_in_same_state() {
        let shared = SharedState::new();
        let mut textarea = TextArea::new();
        for (body, width, truncated) in [
            ("很长的中文任务内容".repeat(20), 24usize, true),
            ("短任务".into(), 160usize, false),
        ] {
            let mut model = focused_todo(&body);
            model
                .presentation_mut()
                .todo_mut()
                .dock_lines(20, width.saturating_sub(2), true);
            assert_eq!(model.presentation().todo().selected_truncated(), truncated);
            let _ = hint(&model);
            handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
            assert_eq!(
                model.presentation().viewer_copy_text().as_deref(),
                Some(body.as_str())
            );
        }
        let mut model = focused_todo(&"很长的中文任务内容".repeat(20));
        model.presentation_mut().todo_mut().dock_lines(20, 22, true);
        assert!(model.presentation().todo().selected_truncated());
        model
            .presentation_mut()
            .todo_mut()
            .dock_lines(20, 998, true);
        assert!(!model.presentation().todo().selected_truncated());
        model.presentation_mut().todo_mut().unfocus();
        assert!(!model.presentation().todo().selected_truncated());
        model.presentation_mut().todo_mut().close();
        assert!(!model.presentation().todo().selected_truncated());
    }

    #[test]
    fn todo_overflow_preview_in_same_frame_and_enter_still_opens_full_text() {
        // Stage 4: the sheet body is a bounded row window; a truncated selected
        // row still exposes the compact `… (+N 行)` preview primitive, and the
        // `Enter` full-text read path is unchanged.
        let body = "任务".repeat(30);
        let mut model = focused_todo(&body);
        let shared = SharedState::new();
        let mut textarea = TextArea::new();
        model.presentation_mut().todo_mut().dock_lines(20, 22, true);
        let overflow = model
            .presentation()
            .todo()
            .selected_overflow(22)
            .expect("truncated selected row overflows in the same frame");
        assert_eq!(overflow.more_lines, 4, "N = 6 - 2 at the 22-column budget");
        for line in &overflow.lines {
            let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            assert!(
                UnicodeWidthStr::width(text.as_str()) <= 22,
                "preview row stays within the bar budget: {text}"
            );
        }
        handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
        assert_eq!(
            model.presentation().viewer_copy_text().as_deref(),
            Some(body.as_str()),
            "Enter still opens the full text (the real readout beyond the preview)"
        );
        handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
        assert!(model.presentation().viewer().is_none());
        assert!(
            model.todo_focused(),
            "Esc returns to the panel, focus intact"
        );
        // 未截断行不产生溢出（既有门控继续生效）。
        let mut short = focused_todo("短任务");
        short
            .presentation_mut()
            .todo_mut()
            .dock_lines(20, 158, true);
        assert!(short.presentation().todo().selected_overflow(158).is_none());
    }

    #[test]
    fn selected_todo_text_respects_filtered_scrolled_rows_and_empty_panels() {
        let mut model = focused_todo("选中的全文");
        model.presentation_mut().todo_mut().dock_lines(1, 12, true);
        assert_eq!(
            model.presentation().todo().selected_text(),
            Some("选中的全文")
        );
        model.presentation_mut().todo_mut().toggle_completed();
        model.presentation_mut().todo_mut().dock_lines(1, 12, true);
        assert_eq!(model.presentation().todo().selected(), 0);
        assert_eq!(
            model.presentation().todo().selected_text(),
            Some("选中的全文")
        );
        model.presentation_mut().todo_mut().apply(Vec::new());
        model.presentation_mut().todo_mut().dock_lines(1, 12, true);
        assert_eq!(model.presentation().todo().selected_text(), None);
        assert!(!model.presentation().todo().selected_truncated());
        assert!(
            model
                .presentation_mut()
                .todo_mut()
                .handle_key(&key(KeyCode::Enter))
                .is_none()
        );
    }

    #[test]
    fn detached_text_survives_source_updates_resize_and_reopening() {
        let mut model = TimelineModel::new();
        model.apply(&PresentationEvent::new(
            1,
            kind::USER_MESSAGE,
            serde_json::json!({"text": "Timeline source"}),
        ));
        model.presentation_mut().toggle_focus();
        model.presentation_mut().jump_end();
        model.presentation_mut().open_viewer();
        let timeline_viewer = model.presentation().viewer().unwrap().clone();
        assert!(!timeline_viewer.detached);
        assert!(model.presentation_mut().handle_key(&key(KeyCode::Enter)));
        assert!(model.presentation().viewer().is_some());
        model.presentation_mut().close_viewer();
        let body = "独立全文\n第二行";
        model.presentation_mut().open_text_viewer("Todo", body);
        model.presentation_mut().viewer_lines(20, 30);
        model.apply(&PresentationEvent::new(
            2,
            kind::USER_MESSAGE,
            serde_json::json!({"text": "new source"}),
        ));
        let selected = model.presentation().selected_id();
        // Width changes and retired presentation toggles must not alter the
        // detached source; `r` is now an ordinary consumed no-op.
        for width in [10, 40, 10] {
            model.presentation_mut().viewer_lines(width, 30);
            assert_eq!(model.presentation().viewer().unwrap().title, "Todo");
        }
        model
            .presentation_mut()
            .handle_key(&key(KeyCode::Char('r')));
        assert_eq!(
            model.presentation().viewer_copy_text().as_deref(),
            Some(body)
        );
        assert_eq!(model.presentation().selected_id(), selected);
        model
            .presentation_mut()
            .open_text_viewer("Other", "fresh text");
        let rows = model.presentation_mut().viewer_lines(40, 30);
        let rendered: String = rows
            .iter()
            .flat_map(|row| row.spans.iter())
            .map(|s| s.content.as_ref())
            .collect();
        assert!(rendered.contains("fresh text"));
        assert!(!rendered.contains(body));
    }
}

#[cfg(test)]
mod login_secret_input_tests {
    use super::*;

    #[test]
    fn masks_input_tracks_only_the_secret_prompt_phase() {
        let mut model = TimelineModel::new();
        // secret prompt → 掩码相位。
        model.apply(
            &crate::dto::PresentationEvent::new(
                u32::MAX,
                crate::dto::kind::LOGIN_ATTEMPT,
                serde_json::json!({
                    "revision": 1,
                    "phase": "prompting",
                    "prompt": { "kind": "secret", "message": "Enter key" }
                }),
            )
            .with_control(true),
        );
        assert!(model.login_masks_input(), "secret prompt 是掩码相位");
        assert!(
            !composer_owns_text_input(&model),
            "模态期 composer 不拥有输入"
        );
    }
}

#[cfg(test)]
mod floor_tiny_width_tests {
    //! 回归：宽度恰 2 列时 fullscreen 地板分支 panic（先于 的既有
    //! 缺陷，空模型即可复现）。合同：`render_frame` 在宽度 1..=40 × 极小高度
    //! 的组合下零 panic；宽档（放得下 CJK 地板文案）的既有文案不得改。

    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    /// 持久缓冲后端（batch1_visual_tests FrameBuf 同款收窄版）：panic 发生在
    /// ratatui 帧缓冲写侧（`index outside of buffer`），后端只须满足
    /// `render_frame` 的 `Backend + io::Write` 约束。
    struct FloorBuf {
        buf: Buffer,
    }

    impl FloorBuf {
        fn text(&self) -> String {
            self.buf
                .content()
                .iter()
                .map(|cell| {
                    cell.symbol()
                        .chars()
                        .filter(|c| !c.is_whitespace())
                        .collect::<String>()
                })
                .collect()
        }
    }

    /// FrameBuf 同款区域滚动（真实 rotate+清空，对应 scrolling-regions 语义）；
    /// 本模块断言不触发滚动，实现只为满足特性腿的完整 trait。
    #[cfg(feature = "scrolling-regions")]
    fn floor_scroll_region(buf: &mut Buffer, region: std::ops::Range<u16>, n: u16, down: bool) {
        let width = buf.area.width as usize;
        let start = (width * region.start.min(buf.area.height) as usize).min(buf.content.len());
        let end = (width * region.end.min(buf.area.height) as usize).min(buf.content.len());
        let cells = width * n as usize;
        if end <= start {
            return;
        }
        if cells >= end - start {
            for cell in &mut buf.content[start..end] {
                *cell = Cell::default();
            }
        } else if down {
            buf.content[start..end].rotate_right(cells);
            for cell in &mut buf.content[start..start + cells] {
                *cell = Cell::default();
            }
        } else {
            buf.content[start..end].rotate_left(cells);
            for cell in &mut buf.content[end - cells..end] {
                *cell = Cell::default();
            }
        }
    }

    impl Backend for FloorBuf {
        type Error = std::io::Error;

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_up(
            &mut self,
            region: std::ops::Range<u16>,
            n: u16,
        ) -> std::io::Result<()> {
            floor_scroll_region(&mut self.buf, region, n, false);
            Ok(())
        }
        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_down(
            &mut self,
            region: std::ops::Range<u16>,
            n: u16,
        ) -> std::io::Result<()> {
            floor_scroll_region(&mut self.buf, region, n, true);
            Ok(())
        }
        fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a Cell)>,
        {
            for (x, y, cell) in content {
                if x < self.buf.area.width && y < self.buf.area.height {
                    self.buf[(x, y)] = cell.clone();
                }
            }
            Ok(())
        }
        fn hide_cursor(&mut self) -> std::io::Result<()> {
            Ok(())
        }
        fn show_cursor(&mut self) -> std::io::Result<()> {
            Ok(())
        }
        fn get_cursor_position(&mut self) -> std::io::Result<Position> {
            Ok(Position::ORIGIN)
        }
        fn set_cursor_position<P: Into<Position>>(&mut self, _p: P) -> std::io::Result<()> {
            Ok(())
        }
        fn size(&self) -> std::io::Result<Size> {
            Ok(self.buf.area.as_size())
        }
        fn window_size(&mut self) -> std::io::Result<WindowSize> {
            Ok(WindowSize {
                columns_rows: self.buf.area.as_size(),
                pixels: Size::new(0, 0),
            })
        }
        fn clear(&mut self) -> std::io::Result<()> {
            Ok(())
        }
        fn clear_region(&mut self, area: ClearType) -> std::io::Result<()> {
            match area {
                ClearType::All => self.clear(),
                _ => Err(std::io::Error::other(format!(
                    "clear_type [{area:?}] not supported with this backend"
                ))),
            }
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl std::io::Write for FloorBuf {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// 触发条件：空模型（零 todo、面板从未打开）的 fullscreen 帧。
    fn render_floor(width: u16, height: u16) -> String {
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        let mut state = TextAreaState::default();
        let mut terminal = Terminal::new(FloorBuf {
            buf: Buffer::empty(Rect::new(0, 0, width, height)),
        })
        .expect("terminal");
        render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("frame");
        terminal.backend().text()
    }

    #[test]
    fn fullscreen_frame_never_panics_from_width_1_to_40_at_tiny_sizes() {
        // 高度档跨全部极小窗分支：h<4 或 w<24 → 地板；w≥24 且 4≤h<7 → 提示+
        // composer 档；w≥24 且 h≥7 → 主管线（最小档 24×7）。宽度
        // 1..=40 连续覆盖 探针边界（1 ok / 2 PANIC / 3、5、9、10 ok）。
        let heights = [1u16, 2, 3, 4, 5, 6, 7, 12, 24];
        let mut panicking = Vec::new();
        for width in 1..=40u16 {
            for &height in &heights {
                let survived = catch_unwind(AssertUnwindSafe(|| {
                    render_floor(width, height);
                }))
                .is_ok();
                if !survived {
                    panicking.push(format!("{width}x{height}"));
                }
            }
        }
        assert!(
            panicking.is_empty(),
            "render_frame panics at tiny sizes: {panicking:?}"
        );
    }

    #[test]
    fn floor_copy_is_untouched_where_the_cjk_copy_fits() {
        // 修复只让位放不下 CJK 文案的宽度档：宽档（w<24 的地板分支内放得下
        // 标题的宽度）照常渲染原标题。
        let screen = render_floor(20, 24);
        assert!(
            screen.contains("终端窗口过小"),
            "floor title intact at width 20: {screen}"
        );
    }

    #[test]
    fn stale_overflow_hint_is_unreachable_when_the_panel_hides_below_16() {
        // 钉子（t4c 移交项的核实结论）：面板因 <16 门槛整块隐藏的帧
        // **不出**陈旧 `Enter 查看` 提示 —— 真实管线上 <16 ⊂ <24 必先进地板
        // 分支并提前 return，`shortcuts_line` 的 bar 槽位根本不在场。场景 =
        // t4c 担心的陈旧态：宽帧里选中行被截断（`selected_truncated` 同帧
        // 回写为 true），随后缩到 15 列 —— 地板帧必须零 todo 碎片、零溢出
        // 提示。
        let mut model = TimelineModel::new();
        model
            .presentation_mut()
            .todo_mut()
            .apply(vec![crate::work_surfaces::TodoItem {
                content: "任务".repeat(50),
                status: "in_progress".into(),
            }]);
        model.presentation_mut().todo_mut().open_and_focus();
        let mut textarea = TextArea::new();
        let mut state = TextAreaState::default();
        // 宽帧：dock 在场，长行被截断 → 陈旧标志置位。
        let mut wide = Terminal::new(FloorBuf {
            buf: Buffer::empty(Rect::new(0, 0, 80, 24)),
        })
        .expect("terminal");
        render_frame(&mut wide, &mut model, &mut textarea, &mut state, true).expect("wide frame");
        assert!(model.presentation().todo().selected_truncated());
        // 缩到 15 列（隐藏档）：地板帧不携带陈旧提示。
        let screen = render_floor(15, 24);
        assert!(
            screen.contains("终端窗口过小"),
            "the floor branch is what rendered: {screen}"
        );
        assert!(
            !screen.contains("查看"),
            "no stale overflow hint in the hidden tier: {screen}"
        );
        assert!(
            !screen.contains('▶'),
            "below 16 nothing todo-shaped renders: {screen}"
        );
    }
}

#[cfg(test)]
mod s4_minimal_replay_turn_head_tests {
    use super::*;
    use crate::dto::kind;
    use serde_json::json;

    #[test]
    fn s4_minimal_replay_never_emits_a_turn_head_block() {
        let mut model = TimelineModel::new();
        model.screen_mode = ScreenMode::Minimal;
        model.apply(&PresentationEvent::new(1, kind::TURN, json!({ "turn": 1 })));
        model.apply(&PresentationEvent::new(
            2,
            kind::USER_MESSAGE,
            json!({ "content": "q1" }),
        ));
        model.apply(&PresentationEvent::new(
            3,
            kind::ASSISTANT_MESSAGE,
            json!({ "content": "a1" }),
        ));
        model.apply(&PresentationEvent::new(
            4,
            kind::TURN,
            json!({ "turn": 1, "reason": { "kind": "completed" } }),
        ));
        let blocks = model.presentation().minimal_replay_blocks();
        let debug = format!("{blocks:?}");
        assert!(!debug.contains("TurnHead"), "{debug}");
        assert!(
            blocks
                .iter()
                .any(|block| matches!(block.1, crate::fullscreen::MinimalReplayBlock::User { .. })),
            "user history still replays: {debug}"
        );
    }
}

#[cfg(test)]
mod approval_expansion_window_tests {
    //! 审批卡 Ctrl+F 展开完整参数后的物理窗口 —— 长参数按宽度
    //! 折行、决策行与收起提示钉住；窗口装不下时给明确的未显示计数。

    use super::*;

    fn model_with_long_arguments() -> TimelineModel {
        let arguments = serde_json::to_string(&serde_json::json!({
            "command": "printf 'one\\ntwo\\nthree'",
            "items": (0..29).collect::<Vec<_>>(),
            "timeoutMs": 60000,
        }))
        .expect("arguments serialize");
        let mut model = TimelineModel::new();
        model.apply(&PresentationEvent::new(
            1,
            kind::TOOL_CALL,
            serde_json::json!({
                "name": "bash",
                "callId": "c-long",
                "view": { "card": "terminal", "title": "printf …", "description": "长参数" },
                "arguments": arguments,
            }),
        ));
        model.apply(&PresentationEvent::new(
            2,
            kind::APPROVAL_REQUEST,
            serde_json::json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-long" }),
        ).with_control(true));
        model
    }

    /// 真实宿主 的卡片形状：verbatim escalation justification
    /// 是一条实际换行 + 约 80 段 `\n` 字面量的长 reason，随后是长单行命令。
    /// reason 会先吃满折叠正文的窗口预算（这正是 Ctrl+F 入口被裁掉的现场）。
    fn model_with_long_reason() -> TimelineModel {
        let justification = (1..=80)
            .map(|n| format!("J06-HOST-BODY-{n:02}\\n"))
            .collect::<String>();
        let reason = format!(
            "escalate sandbox to danger-full-access:\nJ06-HOST-HEAD\\n{justification}J06-HOST-TAIL"
        );
        let command = format!("printf '{}' > host-marker.txt", "ARG ".repeat(90));
        let arguments = serde_json::to_string(&serde_json::json!({
            "command": command,
            "timeoutMs": 60000,
        }))
        .expect("arguments serialize");
        let mut model = TimelineModel::new();
        model.apply(&PresentationEvent::new(
            1,
            kind::TOOL_CALL,
            serde_json::json!({
                "name": "bash",
                "callId": "c-host",
                "view": { "card": "terminal", "title": command },
                "arguments": arguments,
            }),
        ));
        model.apply(&PresentationEvent::new(
            2,
            kind::APPROVAL_REQUEST,
            serde_json::json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-host", "reason": reason }),
        ).with_control(true));
        model
    }

    #[test]
    fn compact_patch_keeps_all_three_targets_and_known_removals() {
        let mut model = TimelineModel::new();
        model.apply(&PresentationEvent::new(
            1,
            kind::TOOL_CALL,
            serde_json::json!({
                "name":"apply_patch","callId":"p","arguments":r#"{"input":"patch source"}"#,
                "view":{"patchPlan":[{"kind":"delete","path":"src/old-theme.js"},
                    {"kind":"add","path":"src/dark-mode.css","added":8,"removed":0},
                    {"kind":"update","path":"src/settings.js","added":1,"removed":1}]}
            }),
        ));
        model.apply(&PresentationEvent::new(
            2,
            kind::APPROVAL_REQUEST,
            serde_json::json!({"requestId":"ap-test","revision":1,"toolName":"apply_patch","callId":"p"}),
        ).with_control(true));
        for h in [4, 8] {
            let frame = text_of(&model.bounded_blocking_lines(44, h, true));
            for token in [
                "删除 1",
                "+9 -1",
                "?",
                "old-theme",
                "dark-mode",
                "settings",
                "▎2",
                "^F",
                "Esc",
            ] {
                assert!(frame.contains(token), "{token}: {frame}");
            }
            assert!(
                frame
                    .lines()
                    .all(|row| crate::selection::display_width(row) <= 44),
                "{frame}"
            );
            assert!(frame.contains("-1 -?"), "{frame}");
            assert_eq!(model.approvals.front().unwrap().buttons.len(), 4);
        }
    }

    #[test]
    fn long_patch_overview_marks_omissions_and_preserves_distinct_full_paths() {
        let mut model = TimelineModel::new();
        let paths = [
            "甲/同名文件很长很长很长.txt",
            "乙/同名文件很长很长很长.txt",
            "目录/第三个文件",
            "目录/第四个文件",
        ];
        let plan: Vec<_> = paths
            .iter()
            .map(|path| serde_json::json!({"kind":"delete","path":path}))
            .collect();
        model.apply(&PresentationEvent::new(
            1,
            kind::TOOL_CALL,
            serde_json::json!({
                "name":"apply_patch","callId":"p","arguments":r#"{"input":"patch source"}"#,
                "view":{"patchPlan":plan}
            }),
        ));
        model.apply(&PresentationEvent::new(
            2,
            kind::APPROVAL_REQUEST,
            serde_json::json!({"requestId":"ap-test","revision":1,"toolName":"apply_patch","callId":"p"}),
        ).with_control(true));
        let frame = text_of(&model.bounded_blocking_lines(44, 4, true));
        assert!(
            frame.contains("删…同名") && frame.contains(" …") && frame.contains("^F"),
            "{frame}"
        );
        let full = text_of(&model.bounded_blocking_lines(44, 16, true));
        for path in paths {
            assert!(full.contains(path), "{full}");
        }
    }

    #[test]
    fn patch_approval_defaults_to_deny_and_expands_the_paired_input() {
        let mut model = TimelineModel::new();
        let input = "*** Begin Patch\n*** Delete File: old\n*** End Patch";
        model.apply(&PresentationEvent::new(1,kind::TOOL_CALL,serde_json::json!({
            "name":"apply_patch","callId":"p",
            "view":{"card":"diff","patchPlan":[{"kind":"delete","path":"old"}]},
            "arguments":serde_json::json!({"input":input,"sandbox_permissions":"workspace-write"}).to_string()
        })));
        model.apply(&PresentationEvent::new(
            2,
            kind::APPROVAL_REQUEST,
            serde_json::json!({"requestId":"ap-test","revision":1,"toolName":"apply_patch","callId":"p"}),
        ).with_control(true));
        let card = text_of(&model.bounded_blocking_lines(44, 7, true));
        assert!(card.contains("删除 1 项") && card.contains("old"), "{card}");
        assert!(handle_approval_key(&ctrl_f(), &mut model).is_none());
        let raw = text_of(&model.bounded_blocking_lines(80, 15, true));
        assert!(
            raw.contains("*** Delete File: old") && raw.contains("workspace-write"),
            "{raw}"
        );
        let action = handle_approval_key(&plain(KeyCode::Enter), &mut model).unwrap();
        assert_eq!(action.r#type, "deny");
        assert_eq!(action.approval_key.as_deref(), Some("p"));
    }

    #[test]
    fn short_approval_card_keeps_its_keys_or_hands_them_to_the_bar() {
        let mut model = TimelineModel::new();
        model.screen_mode = ScreenMode::Fullscreen;
        model.apply(&PresentationEvent::new(
            1,
            kind::APPROVAL_REQUEST,
            serde_json::json!({"requestId":"ap-test","revision":1, "toolName": "bash", "reason": "runs a command" }),
        ).with_control(true));
        // The card explicitly marks unverified arguments.
        assert_eq!(model.blocking_row_count(80, true), 6);
        let rows = model.bounded_blocking_lines(80, 6, true);
        let text = text_of(&rows);
        assert!(
            text.contains("Tab 选择")
                && text.contains("Enter 确认")
                && text.contains("无法唯一核实参数")
                && text.contains("Esc 暂放"),
            "the natural short card shows its own keys: {text}"
        );
        assert!(
            model.approvals.front().is_some_and(|a| a.hint_shown),
            "the card owns the hint here"
        );
        // 阶段 1：删除常驻底部快捷键条，无通知时底部栏为空。
        assert_eq!(model.shortcuts_line(true), None);

        // A slot too short for the hint records `hint_shown == false`.
        let rows = model.bounded_blocking_lines(80, 4, true);
        let text = text_of(&rows);
        assert!(
            !text.contains("Esc 暂放"),
            "no room for the card hint: {text}"
        );
        assert!(
            model.approvals.front().is_some_and(|a| !a.hint_shown),
            "the window recorded the missing hint"
        );

        // A parked card releases the inline rows to the composer.
        model.park_blocking_card();
        for height in [4, 5] {
            assert!(model.bounded_blocking_lines(80, height, true).is_empty());
        }
        assert!(
            model.shortcuts_line(true).is_none(),
            "no duplicated return hint in the bar"
        );
    }

    #[test]
    fn collapsed_long_reason_pins_ctrl_f_above_the_decisions() {
        let mut model = model_with_long_reason();
        // Fullscreen gives the card the row count from `approval_rows`; exercise
        // the physical window directly at common and cramped heights.
        for (width, height) in [
            (100usize, 40usize),
            (100, 20),
            (80, 12),
            (60, 10),
            (40, 8),
            (24, 6),
            (80, 4),
        ] {
            let rows = model.bounded_blocking_lines(width, height, true);
            let text = text_of(&rows);
            assert!(
                rows.len() <= height,
                "width {width} height {height} never exceeds the slot: {text}"
            );
            assert!(
                text.contains("[1] 允许一次") && text.contains("[2] 拒绝"),
                "width {width} height {height} keeps both decisions: {text}"
            );
            assert!(
                text.contains("Ctrl+F"),
                "width {width} height {height} keeps the expansion entry visible: {text}"
            );
        }
        // 3 rows cannot hold status + entry + both decisions: the card honestly
        // names the hidden body and still offers both safe choices.
        let three = text_of(&model.bounded_blocking_lines(80, 3, true));
        assert!(
            three.contains("未显示（窗口过小）"),
            "three rows name the hidden body: {three}"
        );
        assert!(
            three.contains("允许一次") && three.contains("拒绝"),
            "three rows keep both decisions: {three}"
        );
    }

    #[test]
    fn parked_long_reason_card_releases_the_inline_rows_until_restored() {
        let mut model = model_with_long_reason();
        assert!(handle_approval_key(&plain(KeyCode::Esc), &mut model).is_none());
        assert!(model.blocking_parked());
        for height in [40, 12, 6] {
            assert!(model.bounded_blocking_lines(80, height, true).is_empty());
        }
    }

    fn ctrl_f() -> KeyEvent {
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL)
    }

    fn plain(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn shift(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::SHIFT)
    }

    fn text_of(lines: &[Line<'static>]) -> String {
        lines
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn expanded_arguments_wrap_and_keep_the_decision_rows_visible() {
        let mut model = model_with_long_arguments();
        assert!(handle_approval_key(&ctrl_f(), &mut model).is_none());
        let rows = model.bounded_blocking_lines(60, 50, true);
        let text = text_of(&rows);
        assert!(rows.len() <= 50, "never exceeds the card window");
        assert!(
            text.contains("[1] 允许一次") && text.contains("[2] 拒绝"),
            "decision rows stay pinned: {text}"
        );
        assert!(
            text.contains("Ctrl+F 收起完整参数"),
            "collapse hint: {text}"
        );
        assert!(
            text.contains("\"items\"") && text.contains("    28"),
            "deep argument rows are reachable at a tall window: {text}"
        );
    }

    #[test]
    fn tiny_windows_keep_the_decision_rows() {
        let mut model = model_with_long_arguments();
        assert!(handle_approval_key(&ctrl_f(), &mut model).is_none());
        let one = text_of(&model.bounded_blocking_lines(60, 1, true));
        assert!(
            one.contains("允许一次") && !one.contains("拒绝"),
            "one row keeps the cursor decision: {one}"
        );
        let two = text_of(&model.bounded_blocking_lines(60, 2, true));
        assert!(
            two.contains("允许一次") && two.contains("拒绝"),
            "two rows keep both decisions: {two}"
        );

        // Fullscreen 8-9 row screens shrink the card slot to 3-4 rows. The
        // body cannot fit, but the card must say so instead of silently
        // showing only the two decisions.
        let three = text_of(&model.bounded_blocking_lines(60, 3, true));
        assert!(
            three.contains("允许一次") && three.contains("拒绝"),
            "three rows keep both decisions: {three}"
        );
        assert!(
            three.contains("未显示（窗口过小）"),
            "three rows name the hidden body: {three}"
        );

        let four = text_of(&model.bounded_blocking_lines(60, 4, true));
        assert!(
            four.contains("允许一次") && four.contains("拒绝"),
            "four rows keep both decisions: {four}"
        );
        assert!(
            four.contains("PgUp/Dn") && four.contains("/"),
            "four rows expose the live range and scroll entry: {four}"
        );
        assert!(
            four.contains("将执行"),
            "four rows still show one real body row: {four}"
        );
    }

    #[test]
    fn narrow_footer_keeps_the_scroll_entry_inside_the_window() {
        let mut model = model_with_long_arguments();
        assert!(handle_approval_key(&ctrl_f(), &mut model).is_none());
        for width in [47usize, 40, 30, 24, 20] {
            let rows = model.bounded_blocking_lines(width, 10, true);
            let text = text_of(&rows);
            let footer = rows
                .iter()
                .map(|line| line.to_string())
                .find(|line| line.contains("PgUp"))
                .unwrap_or_else(|| panic!("width {width} footer: {text}"));
            assert!(
                UnicodeWidthStr::width(footer.as_str()) <= width,
                "width {width} footer must fit: {footer:?}"
            );
            assert!(
                text.contains("允许一次") && text.contains("拒绝"),
                "width {width} decisions stay pinned: {text}"
            );
        }
    }

    #[test]
    fn expanded_body_is_prepared_once_and_wrapped_once_per_width() {
        let mut model = model_with_long_arguments();
        assert!(
            model
                .approvals
                .front()
                .is_some_and(|approval| approval.argument_lines.is_some()),
            "arguments are reindented when the card is created"
        );
        assert!(handle_approval_key(&ctrl_f(), &mut model).is_none());
        let _ = model.bounded_blocking_lines(40, 12, true);
        let first = model
            .approvals
            .front()
            .and_then(|approval| approval.argument_wrap.as_ref())
            .map(|(_, rows)| std::sync::Arc::clone(rows))
            .expect("wrapped body cached");
        let _ = model.bounded_blocking_lines(40, 12, true);
        let second = model
            .approvals
            .front()
            .and_then(|approval| approval.argument_wrap.as_ref())
            .map(|(_, rows)| std::sync::Arc::clone(rows))
            .expect("wrapped body cached");
        assert!(
            std::sync::Arc::ptr_eq(&first, &second),
            "same width reuses the cached physical rows"
        );
        let _ = model.bounded_blocking_lines(30, 12, true);
        let resized = model
            .approvals
            .front()
            .and_then(|approval| approval.argument_wrap.as_ref())
            .map(|(_, rows)| std::sync::Arc::clone(rows))
            .expect("wrapped body cached");
        assert!(
            !std::sync::Arc::ptr_eq(&first, &resized),
            "a width change re-wraps exactly once for the new width"
        );
    }

    #[test]
    fn expanded_arguments_keep_key_order_duplicates_and_number_literals() {
        let mut model = TimelineModel::new();
        model.apply(&PresentationEvent::new(
            1,
            kind::TOOL_CALL,
            serde_json::json!({
                "name": "bash",
                "callId": "c-verbatim",
                "view": { "card": "terminal", "title": "echo", "description": "" },
                "arguments": r#"{"z":1,"a":2,"z":3,"n":1.40}"#,
            }),
        ));
        model.apply(&PresentationEvent::new(
            2,
            kind::APPROVAL_REQUEST,
            serde_json::json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-verbatim" }),
        ).with_control(true));
        assert!(handle_approval_key(&ctrl_f(), &mut model).is_none());
        let text = text_of(&model.bounded_blocking_lines(60, 30, true));
        let z = text.find("\"z\"").expect("first z");
        let a = text.find("\"a\"").expect("a present");
        assert!(z < a, "model key order survives re-indentation: {text}");
        assert_eq!(
            text.matches("\"z\"").count(),
            2,
            "duplicate keys are not collapsed: {text}"
        );
        assert!(
            text.contains("1.40"),
            "number literal is not re-serialized: {text}"
        );
    }

    #[test]
    fn expanded_long_arguments_scroll_to_the_last_row_at_a_60x20_window() {
        let mut model = model_with_long_arguments();
        assert!(handle_approval_key(&ctrl_f(), &mut model).is_none());
        // The 60x20 Fullscreen card gets a 10-row blocking slot in this
        // layout: header + five body rows + footer + two decisions.
        let mut rows = model.bounded_blocking_lines(60, 10, true);
        let head = text_of(&rows);
        assert!(rows.len() <= 10, "never exceeds the card window: {head}");
        assert!(head.contains("\"items\""), "head visible first: {head}");
        assert!(
            !head.contains("\"timeoutMs\""),
            "the tail starts off-screen, so this is a real scroll: {head}"
        );
        assert!(
            head.contains("PgUp/PgDn") && head.contains("Ctrl+F 收起"),
            "the footer advertises the scroll path: {head}"
        );
        assert!(
            head.contains("[1] 允许一次") && head.contains("[2] 拒绝"),
            "decision rows stay pinned while scrolled: {head}"
        );

        let mut pages = 0;
        while model
            .approvals
            .front()
            .is_some_and(|approval| approval.scroll < approval.scroll_max)
        {
            assert!(
                handle_approval_key(&plain(KeyCode::PageDown), &mut model).is_none(),
                "paging is display-only"
            );
            rows = model.bounded_blocking_lines(60, 10, true);
            pages += 1;
            assert!(pages < 50, "paging makes progress: {}", text_of(&rows));
        }
        let tail = text_of(&rows);
        assert!(tail.contains("28"), "last array item is reachable: {tail}");
        assert!(
            tail.contains("\"timeoutMs\": 60000"),
            "last JSON rows: {tail}"
        );
        assert!(
            tail.lines()
                .any(|line| line.trim_start_matches('┃').trim() == "}"),
            "the final close brace is reachable, not a dead-end count: {tail}"
        );
        assert!(
            tail.contains("[1] 允许一次") && tail.contains("[2] 拒绝"),
            "decisions remain pinned at the tail: {tail}"
        );
        let approval = model.approvals.front().expect("card stays pending");
        assert_eq!(approval.scroll, approval.scroll_max);
        assert!(approval.scroll_max > 0, "the body really overflowed");
        assert!(!model.blocking_parked(), "scrolling never parks");
    }

    #[test]
    fn home_end_and_line_keys_keep_head_and_tail_reachable() {
        let mut model = model_with_long_arguments();
        assert!(handle_approval_key(&ctrl_f(), &mut model).is_none());
        let _ = model.bounded_blocking_lines(60, 10, true);

        assert!(handle_approval_key(&plain(KeyCode::End), &mut model).is_none());
        let tail = text_of(&model.bounded_blocking_lines(60, 10, true));
        assert!(
            tail.contains("\"timeoutMs\": 60000"),
            "End reaches tail: {tail}"
        );

        assert!(handle_approval_key(&plain(KeyCode::Home), &mut model).is_none());
        let head = text_of(&model.bounded_blocking_lines(60, 10, true));
        assert!(head.contains("\"items\""), "Home returns to head: {head}");

        assert!(handle_approval_key(&shift(KeyCode::Down), &mut model).is_none());
        assert_eq!(
            model.approvals.front().map(|approval| approval.scroll),
            Some(1),
            "Shift+↓ moves one physical row"
        );
        assert!(handle_approval_key(&shift(KeyCode::Up), &mut model).is_none());
        assert_eq!(
            model.approvals.front().map(|approval| approval.scroll),
            Some(0),
            "Shift+↑ moves back one row"
        );
    }

    #[test]
    fn expanded_scroll_clamps_across_width_and_height_changes() {
        let mut model = model_with_long_arguments();
        assert!(handle_approval_key(&ctrl_f(), &mut model).is_none());
        let _ = model.bounded_blocking_lines(60, 20, true);
        assert!(handle_approval_key(&plain(KeyCode::End), &mut model).is_none());
        let tail = text_of(&model.bounded_blocking_lines(60, 20, true));
        assert!(
            tail.contains("\"timeoutMs\": 60000"),
            "tail at 60 wide: {tail}"
        );

        // Narrowing re-wraps the same bytes into more rows; the stored offset
        // must clamp into the new range instead of pointing past the end.
        let narrow_rows = model.bounded_blocking_lines(30, 20, true);
        let narrow = text_of(&narrow_rows);
        assert!(narrow_rows.len() <= 20, "narrow window fits: {narrow}");
        assert!(
            narrow.contains("[1] 允许一次") && narrow.contains("[2] 拒绝"),
            "decisions survive narrowing: {narrow}"
        );
        let approval = model.approvals.front().expect("card stays pending");
        assert!(approval.scroll <= approval.scroll_max);
        assert!(
            handle_approval_key(&plain(KeyCode::End), &mut model).is_none(),
            "End is still display-only after re-wrap"
        );
        let narrow_tail = text_of(&model.bounded_blocking_lines(30, 20, true));
        assert!(
            narrow_tail.contains("\"timeoutMs\": 60000"),
            "tail reachable after re-wrap: {narrow_tail}"
        );

        // Shrinking the height clamps the offset too; growing back and pressing
        // End reaches the tail again.
        let short = model.bounded_blocking_lines(60, 5, true);
        assert!(short.len() <= 5, "short window fits: {short:?}");
        let approval = model.approvals.front().expect("card stays pending");
        assert!(approval.scroll <= approval.scroll_max);
        let _ = model.bounded_blocking_lines(60, 20, true);
        assert!(handle_approval_key(&plain(KeyCode::End), &mut model).is_none());
        let grown_tail = text_of(&model.bounded_blocking_lines(60, 20, true));
        assert!(
            grown_tail.contains("\"timeoutMs\": 60000"),
            "tail reachable after growing: {grown_tail}"
        );
    }

    #[test]
    fn scroll_keys_never_move_the_decision_cursor_or_answer() {
        let mut model = model_with_long_arguments();
        assert!(handle_approval_key(&ctrl_f(), &mut model).is_none());
        let _ = model.bounded_blocking_lines(60, 10, true);
        for key in [
            plain(KeyCode::PageDown),
            shift(KeyCode::Down),
            plain(KeyCode::End),
            plain(KeyCode::PageUp),
            shift(KeyCode::Up),
            plain(KeyCode::Home),
        ] {
            assert!(handle_approval_key(&key, &mut model).is_none());
            let approval = model.approvals.front().expect("card stays pending");
            assert_eq!(approval.cursor, 0, "{key:?} does not walk the options");
            assert!(!model.blocking_parked(), "{key:?} does not park");
        }
        assert!(model.has_pending_approval());
    }
}

#[cfg(test)]
mod display_scroll_hint_tests {
    //! 两次独立体验都把 `/display` 自定义列表读成「下方
    //! 条目不可达」—— 可达性本身早有机械回归，缺的是**可发现性**。
    //! 证实旧版的
    //! 「▼ 下方还有 N 项」在窄屏折行时把一条条目折成的多行重复计数，数字甚至
    //! 超过项目数。面板**边框行**右端只有单字符 `▲` / `▼`
    //! （Grok `list_pane::render_corner_indicators` 同形：无数量、无文案，中英
    //! 界面读法一致），方向取自既有可见窗口，末项与全可见时不出现，窄屏折行
    //! 既不重复也不误报。本模块钉这些不变量。
    use super::*;
    use crate::terminal::Terminal;
    use ratatui::backend::TestBackend;
    use serde_json::json;

    /// 真实 17 项 / 6 组目录（`packages/dsh-build-plugin/src/config/display-catalog.ts`），
    /// 当前预设 custom（条目区展开 —— reviewer 实际看到 12 条条目行的形态）。
    fn display_picker_payload() -> serde_json::Value {
        let items = serde_json::json!({
            "user": true, "assistant": true,
            "thinking": true, "tools": true, "mergeTools": true, "contextInjection": false,
            "turnBoundary": true, "stepBoundary": false, "turnTiming": false,
            "toolTiming": false, "turnUsage": false, "messageClock": false,
            "compaction": true, "requestRoute": false, "sessionLifecycle": false,
            "notifications": true, "unknownFallback": false,
        });
        serde_json::json!({
            "catalog": { "groups": [
                { "id": "core", "label": "核心", "items": [
                    { "id": "user", "label": "用户消息", "locked": true },
                    { "id": "assistant", "label": "助手消息", "locked": true },
                ]},
                { "id": "content", "label": "内容", "items": [
                    { "id": "thinking", "label": "思考（Thinking）" },
                    { "id": "tools", "label": "工具调用" },
                    { "id": "mergeTools", "label": "合并连续工具调用" },
                    { "id": "contextInjection", "label": "上下文注入" },
                ]},
                { "id": "structure", "label": "时间线", "items": [
                    { "id": "turnBoundary", "label": "回合完成提示" },
                    { "id": "stepBoundary", "label": "步骤分隔" },
                    { "id": "turnTiming", "label": "轮次计时" },
                    { "id": "toolTiming", "label": "工具计时" },
                    { "id": "turnUsage", "label": "轮次 Token 用量" },
                    { "id": "messageClock", "label": "消息时钟" },
                ]},
                { "id": "metadata", "label": "元数据", "items": [
                    { "id": "compaction", "label": "压缩标记", "locked": true },
                    { "id": "requestRoute", "label": "请求/路由元数据" },
                    { "id": "sessionLifecycle", "label": "会话生命周期" },
                ]},
                { "id": "environment", "label": "环境", "items": [
                    { "id": "notifications", "label": "失焦通知与终端标题" },
                ]},
                { "id": "fallback", "label": "回退", "items": [
                    { "id": "unknownFallback", "label": "未知/插件事件回退" },
                ]},
            ]},
            "current": { "preset": "custom", "items": items },
            "presets": [
                { "id": "default", "items": items },
                { "id": "verbose", "items": items },
                { "id": "debug", "items": items },
                { "id": "custom", "items": items },
            ],
            "scopes": ["session", "project", "user"],
        })
    }

    /// 真实形状的 /statusline 目录（24 项 / 3 组，label 按 `status-catalog.ts`）；
    /// 24 项必超视口，用于确认两个面板共用同一套角标。
    fn status_picker_payload() -> serde_json::Value {
        let groups = [
            (
                "session",
                "会话",
                &[
                    ("workdir", "工作目录"),
                    ("gitBranch", "Git 分支"),
                    ("worktree", "工作树"),
                    ("gitDirty", "未提交改动"),
                    ("model", "模型"),
                    ("provider", "提供方"),
                    ("reasoningEffort", "推理强度"),
                    ("permissionSandbox", "权限/沙盒"),
                    ("sessionNameId", "会话名 / ID"),
                ][..],
            ),
            (
                "progress",
                "进度",
                &[
                    ("turns", "回合数"),
                    ("steps", "步数"),
                    ("turnElapsed", "当前回合用时"),
                    ("runningTasks", "运行任务"),
                    ("llmTime", "模型耗时"),
                    ("toolTime", "工具耗时"),
                    ("avgTTFT", "平均首 Token 延迟"),
                    ("tokPerSec", "Token 速率"),
                    ("activity", "活动指示"),
                    ("queueBadge", "队列角标"),
                ][..],
            ),
            (
                "usage",
                "用量",
                &[
                    ("context", "上下文"),
                    ("cacheHit", "缓存命中"),
                    ("inputTokens", "输入 Token"),
                    ("outputTokens", "输出 Token"),
                ][..],
            ),
        ];
        let catalog_groups: Vec<serde_json::Value> = groups
            .iter()
            .map(|(id, label, items)| {
                serde_json::json!({
                    "id": id,
                    "label": label,
                    "items": items
                        .iter()
                        .map(|(id, label)| serde_json::json!({ "id": id, "label": label }))
                        .collect::<Vec<_>>(),
                })
            })
            .collect();
        serde_json::json!({
            "catalog": { "groups": catalog_groups },
            "current": { "items": {} },
            "scopes": ["session", "project", "user"],
        })
    }

    /// 整屏文本（空白剥离）—— 直接数角标出现次数。
    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| {
                cell.symbol()
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>()
            })
            .collect()
    }

    /// 某一屏行的文本（空白剥离）—— 用于确认角标落在边框行。
    fn row_text(terminal: &Terminal<TestBackend>, y: u16) -> String {
        let buffer = terminal.backend().buffer();
        (0..buffer.area.width)
            .map(|x| {
                buffer[(x, y)]
                    .symbol()
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>()
            })
            .collect()
    }

    fn rows_text(terminal: &Terminal<TestBackend>) -> Vec<String> {
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| row_text(terminal, y))
            .collect()
    }

    fn render(model: &mut TimelineModel, width: u16, height: u16) -> Terminal<TestBackend> {
        let area = Rect::new(0, 0, width, height);
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| {
                let buf = f.buffer_mut();
                for y in 0..area.height {
                    for x in 0..area.width {
                        buf[(x, y)].set_char('X');
                    }
                }
                render_config_picker_overlay(f, model, area);
            })
            .unwrap();
        terminal
    }

    fn model_with_display_picker() -> TimelineModel {
        let mut model = TimelineModel::new();
        model.picker = Some(
            ConfigPicker::from_payload(PickerKind::Display, &display_picker_payload()).unwrap(),
        );
        model
    }

    fn model_with_status_picker() -> TimelineModel {
        let mut model = TimelineModel::new();
        model.picker =
            Some(ConfigPicker::from_payload(PickerKind::Status, &status_picker_payload()).unwrap());
        model
    }

    #[test]
    fn config_edits_emit_immediately_and_remain_open() {
        for (event_kind, payload, key, field, target) in [
            (
                kind::DISPLAY_PICKER,
                display_picker_payload(),
                KeyCode::Right,
                "preset",
                json!("default"),
            ),
            (
                kind::STATUS_PICKER,
                status_picker_payload(),
                KeyCode::Enter,
                "workdir",
                json!(true),
            ),
        ] {
            let mut model = TimelineModel::new();
            let event =
                |payload| PresentationEvent::new(u32::MAX, event_kind, payload).with_control(true);
            model.apply(&event(payload.clone()));
            let save =
                handle_config_picker_key(&KeyEvent::new(key, KeyModifiers::NONE), &mut model)
                    .pop()
                    .unwrap();
            assert_eq!(
                save.values.as_ref().unwrap()["session"]["fields"][field]["desired"],
                target
            );
            let mut projection = payload.clone();
            projection["projection"] = json!(true);
            let receipt = json!({
                "requestId": save.request_id, "sessionId": save.session_id, "generation": save.generation, "saved": {"session": {(field): target}},
                "outcome": "success", "text": "Saved"
            });
            model.apply(
                &PresentationEvent::new(u32::MAX, kind::CONFIG_SAVE_RESULT, receipt)
                    .with_control(true),
            );
            model.apply(&event(projection.clone()));
            assert!(model.config_picker_open());
            assert!(model.toast().is_none());
            assert!(
                handle_config_picker_key(
                    &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
                    &mut model
                )
                .is_empty()
            );
            model.apply(&event(projection));
            assert!(!model.config_picker_open());
        }
    }

    fn down(model: &mut TimelineModel, times: usize) {
        for _ in 0..times {
            let picker = model.picker.as_mut().expect("picker open");
            picker.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        }
    }

    /// 走到最后一条可停驻行（组头不可停驻，靠 picker 自己跳过）。
    fn walk_to_last_row(model: &mut TimelineModel) {
        let limit = model.picker.as_ref().expect("picker open").rows().len() * 2;
        for _ in 0..limit {
            if model.picker.as_ref().unwrap().cursor_at_last_row() {
                return;
            }
            down(model, 1);
        }
        panic!("未走到最后一条可停驻行");
    }

    #[test]
    fn last_selectable_row_ends_the_config_list() {
        for mut model in [model_with_display_picker(), model_with_status_picker()] {
            walk_to_last_row(&mut model);
            let picker = model.config_picker().unwrap();
            assert_eq!(picker.cursor_line() + 1, picker.rows().len());
        }
    }

    #[test]
    fn display_preset_stays_visible_as_items_scroll() {
        for (width, height) in [(60, 20), (120, 24), (44, 7), (22, 8)] {
            let mut model = model_with_display_picker();
            let first = render(&mut model, width, height);
            let initial = buffer_text(&first);
            assert!(initial.contains("▎"), "{initial}");
            assert!(initial.contains("◂") && initial.contains("▸"), "{initial}");
            if height >= 13 {
                assert!(initial.contains("显示预设"), "{initial}");
            }
            walk_to_last_row(&mut model);
            let terminal = render(&mut model, width, height);
            let last = buffer_text(&terminal);
            assert!(last.contains("◂") && last.contains("▸"), "{last}");
            if height >= 13 {
                assert!(last.contains("显示预设"), "{last}");
            }
            let selected = rows_text(&terminal)
                .into_iter()
                .find(|row| row.contains('▎'))
                .unwrap();
            let (_, field) = selected.split_once('▎').unwrap();
            let (label, value) = field.split_once("[]").expect("selected toggle");
            let prefix = label.trim_end_matches('…');
            assert!(
                !prefix.is_empty() && "未知/插件事件回退".starts_with(prefix),
                "{selected}"
            );
            assert!(value.starts_with("关闭"), "{selected}");
            assert!(model.config_picker().unwrap().cursor_at_last_row());
            if width >= 44 {
                assert_eq!(label, "未知/插件事件回退");
                assert!(last.contains("Esc") && last.contains("切换"), "{last}");
            } else {
                assert!(label.ends_with('…'), "{selected}");
                assert!(model.sheet.panel.right() <= width);
            }
        }
    }

    #[test]
    fn hover_leaves_the_preset_selected_and_click_selects_an_item() {
        use crossterm::event::{MouseButton, MouseEventKind};

        let mut model = model_with_display_picker();
        let terminal = render(&mut model, 80, 20);
        let lines = rows_text(&terminal);
        let y = lines.iter().position(|line| line.contains("思考")).unwrap() as u16;
        let x = model.sheet.panel.x + 10;
        let event = |kind| MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        };
        model.handle_config_mouse(&event(MouseEventKind::Moved));
        assert_eq!(model.picker.as_ref().unwrap().cursor_line(), 0);
        model.handle_config_mouse(&event(MouseEventKind::Down(MouseButton::Left)));
        assert_ne!(model.picker.as_ref().unwrap().cursor_line(), 0);
        let key = KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(handle_config_picker_key(&key, &mut model).len(), 1);
        assert_eq!(
            model.picker.as_ref().unwrap().working_preset(),
            Some("custom")
        );
    }

    #[test]
    fn statusline_overflow_shows_a_scroll_thumb_without_a_preset() {
        let mut model = model_with_status_picker();
        let terminal = render(&mut model, 80, 20);
        let text = buffer_text(&terminal);
        assert!(text.contains("▏"), "{text}");
        assert!(!text.contains("显示预设"), "{text}");
    }

    #[test]
    fn no_scroll_thumb_when_the_list_fits() {
        let mut payload = display_picker_payload();
        payload["catalog"]["groups"]
            .as_array_mut()
            .unwrap()
            .truncate(2);
        let mut model = TimelineModel::new();
        model.picker = ConfigPicker::from_payload(PickerKind::Display, &payload);
        let terminal = render(&mut model, 120, 30);
        let text = buffer_text(&terminal);
        assert!(!text.contains("▏"), "{text}");
        assert!(text.contains("思考"));
    }

    #[test]
    fn panels_keep_a_stable_border_and_mask_their_own_area() {
        for (w, h) in [(80, 24), (60, 20), (120, 40)] {
            for mut model in [model_with_display_picker(), model_with_status_picker()] {
                let terminal = render(&mut model, w, h);
                let panel = model.sheet.panel;
                assert!(!panel.is_empty());
                let buffer = terminal.backend().buffer();
                for y in panel.top()..panel.bottom() {
                    for x in panel.left()..panel.right() {
                        assert_ne!(buffer[(x, y)].symbol(), "X");
                    }
                }
                walk_to_last_row(&mut model);
                render(&mut model, w, h);
                assert_eq!(model.sheet.panel, panel);
            }
        }
    }

    #[test]
    fn tab_hint_and_footer_stay_visible() {
        for (w, h) in [(60, 20), (80, 24), (120, 32)] {
            for mut model in [model_with_display_picker(), model_with_status_picker()] {
                let terminal = render(&mut model, w, h);
                let rows = rows_text(&terminal);
                let row = rows
                    .iter()
                    .find(|row| row.contains("?更多"))
                    .expect("one more link");
                let selected_key = if model.picker.as_ref().unwrap().kind == PickerKind::Display {
                    "←→"
                } else {
                    "Space/Enter"
                };
                for key in [selected_key, "Esc"] {
                    assert!(row.contains(key), "{w}×{h} missing {key}: {row}");
                }
                assert_eq!(model.sheet.layout.tabs.len(), 3);
                assert_eq!(rows.iter().filter(|row| row.contains("?更多")).count(), 1);
            }
        }
    }

    #[test]
    fn narrow_config_footer_keeps_the_selected_row_action() {
        use crate::i18n::{Locale, k, set_locale, tr};
        for (locale, width) in [(Locale::En, 60), (Locale::Zh, 44)] {
            set_locale(locale);
            for mut model in [model_with_display_picker(), model_with_status_picker()] {
                let terminal = render(&mut model, width, 24);
                let rows = rows_text(&terminal);
                let more = tr(k::SHEET_HELP).replace(' ', "");
                let footers: Vec<_> = rows.iter().filter(|row| row.contains(&more)).collect();
                assert_eq!(footers.len(), 1);
                let footer = footers[0];
                assert!(
                    footer.contains(
                        if model.picker.as_ref().unwrap().kind == PickerKind::Display {
                            "←→"
                        } else {
                            "Space/Enter"
                        }
                    ) && footer.contains("Esc"),
                    "{width}: {footer}"
                );
                assert!(!model.sheet.layout.header.is_empty(), "{width}: {rows:?}");
            }
        }
    }
}

#[cfg(test)]
mod composer_run_timer_tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// The border label keeps the whole turn timer (no clipping into a bogus
    /// number). Widths where even the timer plus a readable activity label
    /// cannot fit are rejected by `border_run_label_fits` (Minimal then keeps
    /// the agent status row).
    #[test]
    fn long_turn_timer_is_never_clipped_on_the_composer_border() {
        let mut model = TimelineModel::new();
        model.status_items.insert("activity".to_string(), true);
        model.status = crate::status::AgentStatus::Running;
        model.set_turn_started_at_for_test(Some(Instant::now() - Duration::from_secs(601)));
        let line = model
            .composer_run_line(9, ratatui::style::Style::default())
            .expect("running label");
        let text = line.to_string();
        assert!(text.contains("10分1秒"), "timer stays whole: {text:?}");
        assert_eq!(
            unicode_width::UnicodeWidthStr::width(text.as_str()),
            9,
            "label keeps its exact width budget: {text:?}"
        );
        assert!(
            !model.border_run_label_fits(9),
            "9 columns cannot hold timer + gap + a readable label"
        );
    }

    #[test]
    fn elapsed_is_attached_to_the_activity_once_in_both_locales() {
        let mut model = TimelineModel::new();
        model.status_items.insert("activity".to_string(), true);
        model.status = crate::status::AgentStatus::Running;
        model.set_turn_started_at_for_test(Some(Instant::now() - Duration::from_secs(17)));

        crate::i18n::set_locale(crate::i18n::Locale::Zh);
        let text = model
            .composer_run_line(60, ratatui::style::Style::default())
            .expect("running label")
            .to_string();
        assert!(
            text.starts_with(" 运行中 17秒"),
            "Chinese timer follows the activity text: {text:?}"
        );
        assert_eq!(text.matches("17秒").count(), 1, "{text:?}");

        crate::i18n::set_locale(crate::i18n::Locale::En);
        let text = model
            .composer_run_line(60, ratatui::style::Style::default())
            .expect("running label")
            .to_string();
        assert!(
            text.starts_with(" Running for 17s"),
            "English timer follows the activity text: {text:?}"
        );
        assert_eq!(text.matches("17s").count(), 1, "{text:?}");
        crate::i18n::set_locale(crate::i18n::Locale::Zh);
    }
}

#[cfg(test)]
mod picker_panel_unification_tests {
    //! 登录 / 模型 / 设置三类同类选择面板的统一交互：打开期间几何稳定、
    //! 条目单行截断、搜索行与候选行的鼠标命中、滚轮只滚视口、屏外选中先
    //! 显露再执行。

    use super::*;
    use crate::login_picker::{LoginHitRow, LoginModal};
    use crate::model_picker::ModelPicker;
    use crate::settings_picker::{SettingsHitRow, SettingsPicker};
    use crate::terminal::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;
    use serde_json::json;

    fn base(width: u16, height: u16) -> Rect {
        Rect::new(0, 0, width, height)
    }

    fn raw_rows(terminal: &Terminal<TestBackend>) -> Vec<String> {
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                let mut row = String::new();
                for x in 0..buffer.area.width {
                    row.push_str(buffer[(x, y)].symbol());
                }
                row.trim_end().to_string()
            })
            .collect()
    }

    fn draw_login(model: &mut TimelineModel, area: Rect) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|frame| render_login_overlay(frame, model, area))
            .unwrap();
        raw_rows(&terminal)
    }

    fn draw_settings(model: &mut TimelineModel, area: Rect) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|frame| render_settings_picker_overlay(frame, model, area))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..area.height)
            .map(|y| {
                let mut row = String::new();
                let mut x = 0;
                while x < area.width {
                    let symbol = buffer[(x, y)].symbol();
                    row.push_str(symbol);
                    x += crate::selection::display_width(symbol).max(1) as u16;
                }
                row.trim_end().to_string()
            })
            .collect()
    }

    fn draw_model(model: &mut TimelineModel, area: Rect) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|frame| render_model_picker_overlay(frame, model, area))
            .unwrap();
        raw_rows(&terminal)
    }

    fn login_payload(count: usize) -> serde_json::Value {
        let rows: Vec<serde_json::Value> = (0..count)
            .map(|index| {
                json!({
                    "id": format!("target-{index}"),
                    "label": format!("目标 {index:02}"),
                    "detail": format!("method-{index}"),
                    "status": if index % 2 == 0 { "configured" } else { "unknown" },
                })
            })
            .collect();
        json!({
            "revision": 1,
            "phase": "listing",
            "title": "登录",
            "list": { "rows": rows, "filter": "" }
        })
    }

    fn settings_payload(count: usize) -> serde_json::Value {
        let fields: Vec<serde_json::Value> = (0..count)
            .map(|index| {
                json!({
                    "id": format!("field-{index}"),
                    "label": format!("设置 {index:02}"),
                    "kind": "bool",
                    "value": index % 2 == 0,
                })
            })
            .collect();
        json!({ "fields": fields, "scopes": ["user"], "revision": 2 })
    }

    pub(super) fn model_payload(count: usize) -> serde_json::Value {
        let models: Vec<serde_json::Value> = (0..count)
            .map(|index| {
                json!({
                    "provider": "provider-a",
                    "id": format!("model-{index}"),
                    "name": format!("Model {index:02}"),
                })
            })
            .collect();
        json!({
            "stage": "flat",
            "revision": 3,
            "models": models,
            "current": { "provider": "provider-a", "model": "model-0" },
        })
    }

    fn login_model(count: usize) -> TimelineModel {
        let mut model = TimelineModel::new();
        model.login = Some(LoginModal::from_payload(&login_payload(count)).unwrap());
        model
    }

    fn settings_model(count: usize) -> TimelineModel {
        let mut model = TimelineModel::new();
        model.settings_picker =
            Some(SettingsPicker::from_payload(&settings_payload(count)).unwrap());
        model
    }

    fn model_picker_model(count: usize) -> TimelineModel {
        let mut model = TimelineModel::new();
        model.model_picker = Some(ModelPicker::from_payload(&model_payload(count)).unwrap());
        model
    }

    #[test]
    fn login_panel_geometry_is_stable_across_result_counts_and_resize() {
        let mut small = login_model(1);
        draw_login(&mut small, base(100, 30));
        let small_inner = small.login_picker_hit().unwrap().inner;
        let mut many = login_model(24);
        draw_login(&mut many, base(100, 30));
        let many_inner = many.login_picker_hit().unwrap().inner;
        assert!(
            small_inner.height < many_inner.height,
            "short catalog fits a shorter card"
        );
        many.login_mut()
            .unwrap()
            .handle_paste("no matching login target");
        draw_login(&mut many, base(100, 30));
        assert_eq!(
            many.login_picker_hit().unwrap().inner,
            many_inner,
            "filtering keeps the open card and its hit region fixed"
        );
        draw_login(&mut many, base(60, 20));
        let inner = many.login_picker_hit().unwrap().inner;
        assert_ne!(inner, many_inner, "resizing recomputes the open card");
        assert!(inner.x + inner.width <= 60 && inner.y + inner.height <= 20);
    }

    #[test]
    fn settings_and_model_stay_compact_and_keep_open_geometry() {
        let mut small = settings_model(1);
        draw_settings(&mut small, base(100, 30));
        let small_inner = small.settings_picker_hit().unwrap().inner;
        let mut many = settings_model(24);
        draw_settings(&mut many, base(100, 30));
        let many_inner = many.settings_picker_hit().unwrap().inner;
        assert!(
            small_inner.height < many_inner.height,
            "short settings fits a shorter card"
        );
        many.settings_picker_mut()
            .unwrap()
            .handle_paste("no matching setting");
        draw_settings(&mut many, base(100, 30));
        assert_eq!(
            many.settings_picker_hit().unwrap().inner,
            many_inner,
            "filtering preserves the hit region"
        );

        let mut small = model_picker_model(1);
        draw_model(&mut small, base(100, 30));
        let small_inner = small.model_picker_hit().unwrap().inner;
        let mut many = model_picker_model(24);
        draw_model(&mut many, base(100, 30));
        let many_inner = many.model_picker_hit().unwrap().inner;
        assert!(
            small_inner.height < many_inner.height,
            "short catalog is more compact"
        );
        many.model_picker_mut()
            .unwrap()
            .handle_paste("no-match-in-this-catalog");
        draw_model(&mut many, base(100, 30));
        assert_eq!(
            many.model_picker_hit().unwrap().inner,
            many_inner,
            "filter keeps search and hits fixed"
        );
        draw_model(&mut many, base(60, 20));
        assert_ne!(
            many.model_picker_hit().unwrap().inner,
            many_inner,
            "resize recomputes the card"
        );
    }

    #[test]
    fn settings_show_host_labels_and_preview_without_launch_notes() {
        use crate::i18n::{Locale, set_locale};
        set_locale(Locale::Zh);
        let mut model = TimelineModel::new();
        model.settings_picker = SettingsPicker::from_payload(&json!({
            "systemLocale": "zh",
            "fields": [
                { "id": "language", "label": "界面语言", "labels": {"en":"Interface language","zh":"界面语言"}, "kind": "enum", "value": "zh",
                  "options": [{ "id": "zh", "label": "中文" }, { "id": "en", "label": "English" }] },
                { "id": "startupMode", "label": "启动界面", "labels": {"en":"Startup interface","zh":"启动界面"}, "kind": "enum",
                  "value": "fullscreen", "options": [{ "id": "fullscreen", "label": "Fullscreen" },{ "id": "minimal", "label": "Minimal" }] }
            ]
        }));
        let frame = draw_settings(&mut model, base(80, 24)).join(
            "
    ",
        );
        assert!(
            frame.contains("启动界面") && frame.contains("←→ 改值"),
            "{frame}"
        );
        let right = KeyEvent::new(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(handle_settings_picker_key(&right, &mut model).len(), 1);
        let frame = draw_settings(&mut model, base(80, 24)).join(
            "
    ",
        );
        assert!(
            frame.contains("Startup interface") && frame.contains("←→ change"),
            "{frame}"
        );
        assert!(!frame.contains("Takes effect next time"));
        let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
        handle_settings_picker_key(&tab, &mut model);
        assert!(
            draw_settings(&mut model, base(80, 24))
                .join("\n")
                .contains("界面语言")
        );
    }

    #[test]
    fn item16_settings_short_page_uses_only_its_visible_rows() {
        let mut model = TimelineModel::new();
        model.settings_picker = SettingsPicker::from_payload(&json!({
            "fields": [
                { "id": "language", "label": "Language", "kind": "bool", "value": true },
                { "id": "sessionStartup", "label": "Session startup", "kind": "bool", "value": true },
                { "id": "presetDefault", "label": "Preset", "kind": "action", "saveScope": "user" }
            ],
            "notice": "A settings receipt"
        }));
        let area = base(100, 30);
        draw_settings(&mut model, area);
        let defaults = model.sheet.panel;
        handle_settings_picker_key(&KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &mut model);
        let conversation = draw_settings(&mut model, area);
        let panel = model.sheet.panel;
        let hit = model.settings_picker_hit().unwrap();
        assert_eq!(defaults.height - panel.height, 2, "{conversation:?}");
        assert!(hit.search.is_some());
        assert_eq!(hit.rows, [SettingsHitRow::Field(0), SettingsHitRow::None]);
    }
    #[test]
    fn item16_settings_search_keeps_its_hit_and_cursor_while_editing_and_resizing() {
        use crate::list_input::QUERY_CURSOR;
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

        let mut model = settings_model(6);
        let area = base(44, 18);
        draw_settings(&mut model, area);
        let search = model.settings_picker_hit().unwrap().search.unwrap();
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: search.x,
            row: search.y,
            modifiers: KeyModifiers::NONE,
        };
        assert!(handle_settings_picker_mouse(&click, &mut model).is_empty());
        assert!(model.settings_picker().unwrap().filter_focused());
        let query = "中文👩‍💻".repeat(18);
        model.settings_picker_mut().unwrap().handle_paste(&query);
        for width in [44, 60, 40, 80, 44] {
            let area = base(width, 18);
            let before = draw_settings(&mut model, area);
            let panel = model.sheet.panel;
            let hit = model.settings_picker_hit().unwrap().clone();
            assert!(
                before[hit.search.unwrap().y as usize].contains(QUERY_CURSOR),
                "{before:?}"
            );
            handle_settings_picker_key(
                &KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
                &mut model,
            );
            let after = draw_settings(&mut model, area);
            assert_eq!(model.sheet.panel, panel);
            assert_eq!(model.settings_picker_hit().unwrap(), &hit);
            assert!(
                after[hit.search.unwrap().y as usize].contains(QUERY_CURSOR),
                "{after:?}"
            );
        }
        assert_eq!(model.settings_picker().unwrap().filter.text(), query);
    }

    #[test]
    fn model_short_catalog_keeps_all_rows_after_the_search_gap() {
        let mut model = TimelineModel::new();
        let mut payload = model_payload(4);
        payload["current"]["model"] = json!("model-3");
        model.model_picker = ModelPicker::from_payload(&payload);
        for (width, height) in [(120, 40), (80, 24), (60, 20)] {
            let frame = draw_model(&mut model, base(width, height)).join("\n");
            for index in 0..4 {
                assert!(
                    frame.contains(&format!("Model {index:02}")),
                    "{width}x{height}: {frame}"
                );
            }
            assert!(
                !frame.contains(['▲', '▼']),
                "the entire short catalog fits: {frame}"
            );
        }
    }

    #[test]
    fn narrow_model_cards_scroll_and_click_as_one_entry() {
        use crate::model_picker::ModelHitRow;
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let mut model = model_picker_model(30);
        let area = base(44, 24);
        let rows = draw_model(&mut model, area);
        let hit = model.model_picker_hit().unwrap().clone();
        let cards = &model.sheet.layout.row_rects;
        for (index, card) in cards.iter().enumerate() {
            let start = usize::from(card.y - hit.inner.y);
            assert_eq!(card.height, 2);
            assert_eq!(hit.rows[start..start + 2], [ModelHitRow::Row(index); 2]);
            let row = &rows[usize::from(card.y)];
            assert!(
                row.ends_with("provider-a ▏│") || row.ends_with("provider-a  │"),
                "{row}"
            );
        }
        let second_line = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: cards[2].x + 4,
            row: cards[2].y + 1,
            modifiers: KeyModifiers::NONE,
        };
        assert!(handle_model_picker_mouse(&second_line, &mut model).is_empty());
        assert_eq!(model.model_picker().unwrap().cursor.cursor(), 2);
        let page = model
            .model_picker()
            .unwrap()
            .viewport
            .page_height()
            .unwrap();
        assert_eq!(page, model.sheet.layout.row_rects.len());
        let key = KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE);
        handle_model_picker_key(&key, &mut model);
        draw_model(&mut model, area);
        let cursor = model.model_picker().unwrap().cursor.cursor();
        assert_eq!(cursor, 2 + page);
        let hits = &model.model_picker_hit().unwrap().rows;
        assert_eq!(
            hits.iter()
                .filter(|&&hit| hit == ModelHitRow::Row(cursor))
                .count(),
            2
        );
    }

    #[test]
    fn model_effort_escape_restores_flat_view_and_closed_pick_ignores_results() {
        let mut model = model_picker_model(30);
        let area = base(60, 20);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        model.model_picker_mut().unwrap().handle_paste("model");
        draw_model(&mut model, area);
        handle_model_picker_key(&key(KeyCode::PageDown), &mut model);
        draw_model(&mut model, area);
        let before = model.model_picker().unwrap();
        let cursor = before.cursor.cursor();
        let anchor = before.viewport.anchor();
        let pick = handle_model_picker_key(&key(KeyCode::Enter), &mut model)
            .pop()
            .unwrap();
        let result = PresentationEvent::new(
            0xffff_ffff,
            kind::MODEL_PICKER,
            json!({
                "stage": "reasoning", "requestId": pick.request_id,
                "provider": pick.provider, "model": pick.model, "revision": pick.revision,
                "efforts": [{ "id": "high", "name": "High" }]
            }),
        );
        model.apply(&result);
        assert_eq!(
            model.model_picker().unwrap().stage,
            crate::model_picker::ModelStage::Reasoning
        );
        handle_model_picker_key(&key(KeyCode::Esc), &mut model);
        let restored = model.model_picker().unwrap();
        assert_eq!(restored.filter.text(), "model");
        assert_eq!(restored.cursor.cursor(), cursor);
        assert_eq!(restored.viewport.anchor(), anchor);

        let pick = handle_model_picker_key(&key(KeyCode::Enter), &mut model)
            .pop()
            .unwrap();
        handle_model_picker_key(&key(KeyCode::Esc), &mut model);
        model.apply(&PresentationEvent::new(
            0xffff_ffff,
            kind::MODEL_PICKER,
            json!({
                "stage": "resolved", "requestId": pick.request_id,
                "provider": pick.provider, "model": pick.model, "revision": pick.revision,
            }),
        ));
        assert!(!model.is_model_picker_open());
        assert!(model.pending_model_apply.is_none());
    }

    #[test]
    fn model_pilot_tabs_use_list_focus_and_search_retains_its_cursor() {
        use crate::model_picker::{ModelHitRow, ModelPickerScope};
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

        let mut model = model_picker_model(30);
        let area = base(80, 24);
        draw_model(&mut model, area);
        let hit = model.model_picker_hit().unwrap().clone();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let click = |area: Rect| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: area.x,
            row: area.y,
            modifiers: KeyModifiers::NONE,
        };

        assert!(hit.scopes.iter().all(|area| !area.is_empty()));
        assert_eq!(
            hit.rows[..5],
            [
                ModelHitRow::Filter,
                ModelHitRow::None,
                ModelHitRow::None,
                ModelHitRow::None,
                ModelHitRow::Row(0)
            ]
        );
        assert_eq!(hit.body.y, model.sheet.layout.search.unwrap().bottom() + 3);
        assert_eq!(
            model.model_picker().unwrap().scope,
            Some(ModelPickerScope::Session)
        );
        assert!(handle_model_picker_key(&key(KeyCode::Right), &mut model).is_empty());
        assert_eq!(
            model.model_picker().unwrap().scope,
            Some(ModelPickerScope::Session)
        );
        assert!(handle_model_picker_key(&key(KeyCode::Tab), &mut model).is_empty());
        assert_eq!(
            model.model_picker().unwrap().scope,
            Some(ModelPickerScope::Profile)
        );
        handle_model_picker_key(
            &KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
            &mut model,
        );
        assert_eq!(
            model.model_picker().unwrap().scope,
            Some(ModelPickerScope::Session)
        );
        handle_model_picker_mouse(&click(hit.scopes[1]), &mut model);
        handle_model_picker_mouse(&click(hit.scopes[1]), &mut model);
        assert_eq!(
            model.model_picker().unwrap().scope,
            Some(ModelPickerScope::Profile)
        );

        let scroll = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            ..click(hit.body)
        };
        handle_model_picker_mouse(
            &MouseEvent {
                row: hit.body.y - 1,
                ..scroll
            },
            &mut model,
        );
        assert_eq!(model.model_picker().unwrap().viewport.anchor(), 0);
        handle_model_picker_mouse(&scroll, &mut model);
        let picker = model.model_picker().unwrap();
        assert_eq!(picker.viewport.anchor(), 3);
        assert_eq!(
            picker.cursor.cursor(),
            0,
            "wheel keeps the selected identity"
        );
        handle_model_picker_key(&key(KeyCode::PageDown), &mut model);
        assert!(model.model_picker().unwrap().cursor.cursor() > 1);
        handle_model_picker_key(&key(KeyCode::PageUp), &mut model);
        assert_eq!(model.model_picker().unwrap().cursor.cursor(), 0);

        model.model_picker_mut().unwrap().handle_paste("model");
        handle_model_picker_key(&key(KeyCode::Left), &mut model);
        let picker = model.model_picker().unwrap();
        assert!(picker.filter_focused);
        assert_eq!(picker.filter.split_at_cursor(), ("mode", "l"));
        assert_eq!(picker.scope, Some(ModelPickerScope::Profile));
        handle_model_picker_key(
            &KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
            &mut model,
        );
        assert_eq!(model.model_picker().unwrap().filter.text(), "model");

        // Refreshes keep the editor, pending scope and list geometry across revisions.
        let refreshed = |count, revision| {
            let mut payload = model_payload(count);
            payload["projection"] = json!(true);
            payload["revision"] = json!(revision);
            payload
        };
        draw_model(&mut model, area);
        let hit = model.model_picker_hit().unwrap().clone();
        model.apply(&PresentationEvent::new(
            0xffff_ffff,
            kind::MODEL_PICKER,
            refreshed(30, 4),
        ));
        draw_model(&mut model, area);
        let picker = model.model_picker().unwrap();
        assert_eq!(picker.filter.split_at_cursor(), ("mode", "l"));
        assert_eq!(picker.scope, Some(ModelPickerScope::Profile));
        assert_eq!(model.model_picker_hit().unwrap().inner, hit.inner);
        assert_eq!(model.model_picker_hit().unwrap().body, hit.body);
        assert_eq!(model.sheet.search_cursor.unwrap().y, hit.inner.y);

        model.apply(&PresentationEvent::new(
            0xffff_ffff,
            kind::MODEL_PICKER,
            refreshed(6, 5),
        ));
        draw_model(&mut model, area);
        let picker = model.model_picker().unwrap();
        assert_eq!(picker.filter.split_at_cursor(), ("mode", "l"));
        assert_eq!(picker.scope, Some(ModelPickerScope::Profile));
        let resized = model.model_picker_hit().unwrap();
        assert_eq!(resized.body.height, 6);
        assert!(resized.inner.height < hit.inner.height);
        assert_eq!(model.sheet.search_cursor.unwrap().y, resized.inner.y);
    }

    #[test]
    fn changing_a_setting_keeps_the_list_geometry() {
        let mut model = settings_model(5);
        draw_settings(&mut model, base(80, 24));
        let inner = model.settings_picker_hit().unwrap().inner;
        handle_settings_picker_key(
            &KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
            &mut model,
        );
        draw_settings(&mut model, base(80, 24));
        assert_eq!(model.settings_picker_hit().unwrap().inner, inner);
    }

    #[test]
    fn long_login_rows_stay_one_line_and_the_detail_view_shows_the_full_text() {
        let mut payload = login_payload(3);
        payload["list"]["rows"][0]["label"] =
            json!("一个非常非常长的登录目标名称，远超面板可用宽度");
        let mut model = TimelineModel::new();
        model.login = Some(LoginModal::from_payload(&payload).unwrap());
        let rows = draw_login(&mut model, base(60, 20));
        let hit = model.login_picker_hit().unwrap().clone();
        // 每一行候选只占一行：同一个可见行下标只出现一次（不折行续行）。
        let listed: Vec<usize> = hit
            .rows
            .iter()
            .filter_map(|row| match row {
                LoginHitRow::Row(index) => Some(*index),
                _ => None,
            })
            .collect();
        assert_eq!(listed, vec![0, 1, 2], "单行截断，一条候选一行");
        assert!(
            rows.iter().any(|row| row.contains('…')),
            "超宽行以 … 截断: {rows:?}"
        );
        // 详情视图给全文。
        model
            .login_mut()
            .unwrap()
            .handle_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        let detail = draw_login(&mut model, base(60, 20));
        let joined: String = detail
            .iter()
            .map(|row| row.split_whitespace().collect::<String>())
            .collect();
        assert!(
            joined.contains("一个非常非常长的登录目标名称，远超面板可用宽度"),
            "详情按宽度折行后可读完整名称: {detail:?}"
        );
    }

    #[test]
    fn clicking_the_search_rows_focuses_the_query_in_all_three_panels() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let click = |x: u16, y: u16| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        };
        // login
        let mut model = login_model(2);
        draw_login(&mut model, base(80, 24));
        let search = model.sheet.layout.search.expect("search row is hittable");
        assert!(handle_login_picker_mouse(&click(search.x + 2, search.y), &mut model).is_empty());
        assert!(model.login().unwrap().filter_focused);
        // settings
        let mut model = settings_model(3);
        draw_settings(&mut model, base(80, 24));
        let hit = model.settings_picker_hit().unwrap().clone();
        let search = hit.search.expect("search row is hittable");
        handle_settings_picker_mouse(&click(search.x + 2, search.y), &mut model);
        assert!(model.settings_picker().unwrap().filter_focused());
        // model (flat filter line)
        let mut model = model_picker_model(3);
        draw_model(&mut model, base(80, 24));
        let hit = model.model_picker_hit().unwrap().clone();
        let offset = hit
            .rows
            .iter()
            .position(|row| *row == crate::model_picker::ModelHitRow::Filter)
            .expect("filter row is hittable");
        handle_model_picker_mouse(
            &click(hit.inner.x + 2, hit.inner.y + offset as u16),
            &mut model,
        );
        assert_eq!(
            model.model_picker().unwrap().filter.text(),
            "",
            "单击筛选行只聚焦查询，不改内容"
        );
    }

    #[test]
    fn settings_wheel_keeps_the_selection_and_enter_reveals_before_writing() {
        use crossterm::event::{MouseEvent, MouseEventKind};
        let mut model = settings_model(30);
        handle_settings_picker_key(
            &KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
            &mut model,
        );
        draw_settings(&mut model, base(80, 24));
        let hit = model.settings_picker_hit().unwrap().clone();
        let scroll = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: hit.inner.x + 2,
            row: hit.inner.y + 1,
            modifiers: KeyModifiers::NONE,
        };
        for _ in 0..20 {
            handle_settings_picker_mouse(&scroll, &mut model);
        }
        draw_settings(&mut model, base(80, 24));
        assert_eq!(
            model.settings_picker().unwrap().cursor.cursor(),
            0,
            "滚轮只滚视口、不改选中"
        );
        assert!(
            !model.settings_picker().unwrap().viewport.following(),
            "窗口与选中已拆开"
        );
        // 第一次 Enter 只显露，绝不改一个看不见的字段。
        assert!(
            handle_settings_picker_key(
                &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                &mut model
            )
            .is_empty()
        );
        assert!(model.settings_picker().unwrap().viewport.following());
        // A second Enter confirms the visible draft.
        let actions = handle_settings_picker_key(
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &mut model,
        );
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "config-save");
    }
    #[test]
    fn wheel_scrolls_the_window_and_enter_reveals_the_offscreen_selection_first() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let mut model = login_model(30);
        draw_login(&mut model, base(80, 24));
        let hit = model.login_picker_hit().unwrap().clone();
        let scroll = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: hit.inner.x + 2,
            row: hit.inner.y + 1,
            modifiers: KeyModifiers::NONE,
        };
        for _ in 0..20 {
            handle_login_picker_mouse(&scroll, &mut model);
        }
        // 每帧渲染会在滚轮之后重算窗口（真实事件循环同样如此）。
        draw_login(&mut model, base(80, 24));
        let selected = {
            let login = model.login().unwrap();
            login
                .visible_rows()
                .nth(login.cursor.cursor())
                .map(|row| row.id.clone())
        };
        assert_eq!(
            selected.as_deref(),
            Some("target-0"),
            "滚轮只滚视口、不改选中"
        );
        assert!(!model.login().unwrap().viewport.selection_visible(0));
        // 第一次 Enter 只显露；再次 Enter 才执行。
        assert!(
            handle_login_key(
                &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                &mut model
            )
            .is_empty()
        );
        assert!(model.login_open());
        let actions = handle_login_key(
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &mut model,
        );
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].row_id.as_deref(), Some("target-0"));
        let _ = MouseButton::Left;
    }
}

#[cfg(test)]
mod picker_panel_followup_tests {
    //! 审查后续修：settings 搜索行的 bracketed paste / Ctrl+V、三类详情视图
    //! 的滚动与窗口恢复、窄窗钉底信息保留、滚轮后 `gg`/`G` 立即生效。

    use super::picker_panel_unification_tests::model_payload;
    use super::*;
    use crate::clipboard::{PasteProbeOutcome, ProbeImage};
    use crate::login_picker::LoginModal;
    use crate::model_picker::ModelPicker;
    use crate::settings_picker::SettingsPicker;
    use crate::terminal::Terminal;
    use crate::tui::paste::apply_paste_probe;
    use crossterm::event::{MouseButton, MouseEventKind};
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;
    use serde_json::json;

    fn base(width: u16, height: u16) -> Rect {
        Rect::new(0, 0, width, height)
    }

    fn rows(terminal: &Terminal<TestBackend>) -> Vec<String> {
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                let mut row = String::new();
                for x in 0..buffer.area.width {
                    row.push_str(buffer[(x, y)].symbol());
                }
                row.trim_end().to_string()
            })
            .collect()
    }

    fn draw_login(model: &mut TimelineModel, area: Rect) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|frame| render_login_overlay(frame, model, area))
            .unwrap();
        rows(&terminal)
    }

    fn draw_settings(model: &mut TimelineModel, area: Rect) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|frame| render_settings_picker_overlay(frame, model, area))
            .unwrap();
        rows(&terminal)
    }

    fn draw_model(model: &mut TimelineModel, area: Rect) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|frame| render_model_picker_overlay(frame, model, area))
            .unwrap();
        rows(&terminal)
    }

    /// 去掉 buffer 里的宽字符续格空白（CJK 在测试缓冲里逐 cell 展开）。
    fn flat_text(rows: &[String]) -> String {
        rows.iter()
            .flat_map(|row| row.chars())
            .filter(|ch| !ch.is_whitespace())
            .collect()
    }

    fn login_payload(count: usize) -> serde_json::Value {
        let rows: Vec<serde_json::Value> = (0..count)
            .map(|index| {
                json!({
                    "id": format!("target-{index}"),
                    "label": format!("目标 {index:02}"),
                    "detail": format!("method-{index}"),
                    "status": "configured",
                })
            })
            .collect();
        json!({
            "revision": 1,
            "phase": "listing",
            "title": "登录",
            "list": { "rows": rows, "filter": "" }
        })
    }

    fn settings_payload(count: usize) -> serde_json::Value {
        let fields: Vec<serde_json::Value> = (0..count)
            .map(|index| {
                json!({
                    "id": format!("field-{index}"),
                    "label": format!("设置 {index:02}"),
                    "kind": "bool",
                    "value": false,
                })
            })
            .collect();
        json!({ "fields": fields, "scopes": ["session", "project", "user"], "scope": "user", "revision": 2 })
    }

    fn reasoning_payload(count: usize) -> serde_json::Value {
        let efforts: Vec<serde_json::Value> = (0..count)
            .map(|index| json!({ "id": format!("e{index}"), "name": format!("Effort {index:02}") }))
            .collect();
        json!({
            "stage": "reasoning",
            "revision": 3,
            "provider": "provider-a",
            "model": "model-1",
            "efforts": efforts,
            "defaultEffort": "e0",
            "current": { "provider": "provider-a", "model": "model-1", "reasoningEffort": "e0" },
        })
    }

    fn scroll(model: &mut TimelineModel, down: bool, times: usize) {
        use crossterm::event::{MouseEvent, MouseEventKind};
        let (column, row) = model
            .settings_picker_hit()
            .map(|hit| (hit.inner.x + 1, hit.inner.y + 1))
            .or_else(|| {
                model
                    .login_picker_hit()
                    .map(|hit| (hit.inner.x + 1, hit.inner.y + 1))
            })
            .or_else(|| {
                model
                    .model_picker_hit()
                    .map(|hit| (hit.inner.x + 1, hit.inner.y + 1))
            })
            .unwrap_or((1, 1));
        let event = MouseEvent {
            kind: if down {
                MouseEventKind::ScrollDown
            } else {
                MouseEventKind::ScrollUp
            },
            column,
            row,
            modifiers: KeyModifiers::NONE,
        };
        for _ in 0..times {
            if model.settings_picker_open() {
                handle_settings_picker_mouse(&event, model);
            } else if model.login_open() {
                handle_login_picker_mouse(&event, model);
            } else if model.is_model_picker_open() {
                handle_model_picker_mouse(&event, model);
            }
        }
    }

    #[test]
    fn tiny_narrow_settings_keep_the_field_action_scope_and_one_list_row() {
        for (width, height) in [(44u16, 8u16), (44, 7), (44, 6)] {
            let mut model = TimelineModel::new();
            model.settings_picker =
                Some(SettingsPicker::from_payload(&settings_payload(6)).unwrap());
            let rows = draw_settings(&mut model, base(width, height));
            let text = flat_text(&rows);
            let footer_area = model.sheet.layout.footer.expect("settings footer row");
            let footer = rows[usize::from(footer_area.y)]
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>();
            for needle in ["Space/Enter", "Esc", "?"] {
                assert!(
                    footer.contains(needle),
                    "{width}x{height}: one footer line keeps {needle:?}: {rows:?}"
                );
            }
            assert!(
                text.contains("[默认]"),
                "{width}x{height}: save scope stays visible: {rows:?}"
            );
            assert!(
                text.contains("设置00"),
                "{width}x{height}: at least one field row stays visible: {rows:?}"
            );
        }
    }

    #[test]
    fn tiny_narrow_model_and_login_keep_identity_and_core_keys() {
        // effort 子阶段同样窄且矮：路由身份（provider/model/effort）+ 核心键
        // 与 gg/G、Tab 都在，且至少一行候选。
        for (width, height) in [(44u16, 8u16), (44, 7)] {
            let mut model = TimelineModel::new();
            model.model_picker = Some(ModelPicker::from_payload(&reasoning_payload(20)).unwrap());
            let rows = draw_model(&mut model, base(width, height));
            let text = flat_text(&rows);
            for needle in ["已选", "provider-a"] {
                assert!(
                    text.contains(needle),
                    "{width}x{height}: keeps {needle:?}: {rows:?}"
                );
            }
            let footer_row = rows
                .iter()
                .find(|row| row.contains("Enter"))
                .expect("model footer row");
            let footer = footer_row
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>();
            for needle in ["Enter", "Esc", "?"] {
                assert!(
                    footer.contains(needle),
                    "{width}x{height}: one footer line keeps {needle:?}: {rows:?}"
                );
            }
            assert!(
                text.contains("Effort"),
                "{width}x{height}: one candidate row stays visible: {rows:?}"
            );
        }

        // 登录列表：图例 + 单行 footer（核心键 + gg/G + v）与至少一行候选。
        for (width, height) in [(44u16, 8u16), (44, 7)] {
            let mut model = TimelineModel::new();
            model.login = Some(LoginModal::from_payload(&login_payload(20)).unwrap());
            let rows = draw_login(&mut model, base(width, height));
            let text = flat_text(&rows);
            let footer_row = rows
                .iter()
                .find(|row| row.contains("Enter"))
                .expect("login footer row");
            let footer = footer_row
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>();
            for needle in ["↑/↓", "Enter", "Esc", "?"] {
                assert!(
                    footer.contains(needle),
                    "{width}x{height}: one login footer line keeps {needle:?}: {rows:?}"
                );
            }
            assert!(
                text.contains("target-0") || text.contains("目标00"),
                "{width}x{height}: one candidate row stays visible: {rows:?}"
            );
        }
    }

    #[test]
    fn settings_toggle_hint_survives_common_widths() {
        // 回归： / Cmd+, 开关提示曾在约 44–134 列整体消失（compact 档
        // 没有它），80 列尤其明显。现在 footer 档位把开关提示算作核心操作：
        // 80 列给完整 chord，60 列给最短真实开关词，44 列至少写；全部保持
        // 在**同一条物理行**上、与 ←→/Enter/Esc 并列。
        for (width, height, needles) in [
            (80u16, 24u16, vec!["Space/Enter", "Esc", "?"]),
            (60, 24, vec!["Space/Enter", "Esc", "?"]),
            (44, 8, vec!["Space/Enter", "Esc", "?"]),
        ] {
            let mut model = TimelineModel::new();
            model.settings_picker =
                Some(SettingsPicker::from_payload(&settings_payload(6)).unwrap());
            let rows = draw_settings(&mut model, base(width, height));
            let footer_rows: Vec<&String> = rows
                .iter()
                .filter(|row| row.contains("Space/Enter"))
                .collect();
            assert_eq!(
                footer_rows.len(),
                1,
                "{width}x{height}: footer is exactly one physical line: {rows:?}"
            );
            let footer = footer_rows[0]
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>();
            for needle in needles {
                assert!(
                    if needle == "Tab" {
                        rows.iter().any(|row| row.contains(needle))
                    } else {
                        footer.contains(needle)
                    },
                    "{width}x{height}: footer keeps {needle:?}: {rows:?}"
                );
            }
        }
    }

    #[test]
    fn settings_preset_parent_footer_names_the_open_key() {
        use crate::i18n::{Locale, LocaleOverride};

        let fields = json!([
            {"id":"theme","kind":"enum","value":"catppuccin",
             "labels":{"en":"Theme","zh":"界面主题"},
             "options":[{"id":"catppuccin","label":"Catppuccin"},{"id":"dark","label":"Dark"}]},
            {"id":"presetDefault","kind":"action","saveScope":"user","value":"",
             "labels":{"en":"Default agent preset","zh":"新会话默认预设"}},
        ]);
        for (locale, open, more) in [
            (Locale::En, "Enteropen", "?More"),
            (Locale::Zh, "Enter打开", "?更多"),
        ] {
            let _locale = LocaleOverride::new(Some(locale));
            for screen_mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
                let mut model = TimelineModel::new();
                model.screen_mode = screen_mode;
                model.settings_picker =
                    SettingsPicker::from_payload(&json!({"fields":fields,"revision":2}));
                for code in [KeyCode::Right, KeyCode::Down] {
                    let key = KeyEvent::new(code, KeyModifiers::NONE);
                    handle_settings_picker_key(&key, &mut model);
                }
                let picker = model.settings_picker().unwrap();
                assert!(picker.pending.field("user", "theme").is_some());
                assert_eq!(picker.selected_field_id().as_deref(), Some("presetDefault"));

                let mut input = TextArea::new();
                for width in [60, 44, 50, 55, 65, 70, 80] {
                    let frame = rendered_text(&mut model, &mut input, width, 24);
                    let footers: Vec<_> = frame
                        .lines()
                        .filter(|line| line.split_whitespace().collect::<String>().contains(more))
                        .collect();
                    assert_eq!(
                        footers.len(),
                        1,
                        "{locale:?} {screen_mode:?} {width}: {frame}"
                    );
                    let footer = footers[0];
                    let (keys, _) = footer.split_once(" ?").expect("gap before More");
                    let keys = keys.split_whitespace().collect::<String>();
                    assert!(
                        keys.contains(open) && keys.contains("Enter") && keys.contains("Esc"),
                        "{locale:?} {screen_mode:?} {width}: {footer}"
                    );
                }
            }
        }
    }

    #[test]
    fn settings_help_blocks_direct_and_delayed_paste_until_closed() {
        let mut model = TimelineModel::new();
        model.settings_picker = SettingsPicker::from_payload(&settings_payload(3));
        let shared = SharedState::new();
        let mut textarea = TextArea::new();
        textarea.set_text("draft");
        let key = |code, modifiers| KeyEvent::new(code, modifiers);
        handle_key(
            &key(KeyCode::Char('?'), KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(model.scoped_help_open());

        handle_key(
            &key(KeyCode::Char('v'), KeyModifiers::CONTROL),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(shared.paste_probe_rx.lock().unwrap().is_none());
        handle_paste("from terminal", &mut textarea, &mut model);
        apply_paste_probe(
            &mut textarea,
            &mut model,
            PasteProbeOutcome::Text("delayed clipboard".into()),
        );
        assert!(model.settings_picker().unwrap().filter.text().is_empty());
        assert_eq!(textarea.text(), "draft");

        handle_key(
            &key(KeyCode::Esc, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(!model.scoped_help_open());
        handle_paste("search", &mut textarea, &mut model);
        assert_eq!(model.settings_picker().unwrap().filter.text(), "search");
        assert_eq!(textarea.text(), "draft");
    }

    #[test]
    fn narrow_settings_put_scope_in_the_title_and_keep_keyboard_page_switching() {
        use crate::settings_picker::SettingsPage;

        let mut model = TimelineModel::new();
        model.settings_picker = SettingsPicker::from_payload(&settings_payload(3));
        let area = base(40, 16);
        let rows = draw_settings(&mut model, area);
        let text = flat_text(&rows);
        assert!(text.contains("设置[默认]"), "{rows:?}");
        assert!(model.sheet.layout.tabs.is_empty());
        handle_settings_picker_key(
            &KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
            &mut model,
        );
        assert_eq!(model.settings_picker().unwrap().page, SettingsPage::Project);
        assert!(flat_text(&draw_settings(&mut model, area)).contains("设置[项目]"));
        handle_settings_picker_key(&KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &mut model);
        assert_eq!(
            model.settings_picker().unwrap().page,
            SettingsPage::Defaults
        );
    }

    #[test]
    fn settings_default_preset_saves_from_child_and_failure_restores_parent_value() {
        use crate::settings_picker::DefaultPreset;
        use crate::tui::modal_sheet::ModalLayer;

        let mut model = TimelineModel::new();
        let apply = |model: &mut TimelineModel, event_kind, payload| {
            model.apply(&PresentationEvent::new(u32::MAX, event_kind, payload).with_control(true));
        };
        apply(
            &mut model,
            kind::CHAT_START,
            json!({"sessionId":"s","generation":1}),
        );
        let fields = json!([
            {"id":"language","label":"Language","kind":"bool","value":true},
            {"id":"presetDefault","label":"Default agent preset","kind":"action","saveScope":"user","value":""},
        ]);
        let parent = json!({"fields": fields, "revision":2});
        apply(&mut model, kind::SETTINGS_PICKER, parent.clone());
        apply(
            &mut model,
            kind::AGENT_PRESET_DEFAULT,
            json!({"id":"standard","explicit":null,"name":"Standard","canOpen":true}),
        );
        model.settings_picker_mut().unwrap().handle_paste("Default");
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert!(handle_settings_picker_key(&enter, &mut model).is_empty());
        let nav = handle_settings_picker_key(&enter, &mut model)
            .pop()
            .unwrap();
        assert_eq!(nav.r#type, "agent-preset-open");
        apply(
            &mut model,
            kind::AGENT_PRESET_PICKER,
            json!({
                "settingsRequest":nav.request_id,
                "defaultId":"standard","current":"standard","defaultOnly":true,
                "window":{"sessionId":"s","generation":1},
                "rows":[
                    {"id":"standard","name":"Standard","description":""},
                    {"id":"minimal","name":"Minimal","description":""},
                ],
            }),
        );
        assert_eq!(model.sheet_to_render(), Some(ModalLayer::Preset));
        assert!(
            draw_settings(&mut model, base(80, 24))
                .iter()
                .all(|row| row.is_empty())
        );
        handle_preset_picker_key(
            &KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            &mut model,
        );
        let details = KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL);
        let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        assert!(handle_preset_picker_key(&details, &mut model).is_none());
        assert!(handle_preset_picker_key(&enter, &mut model).is_none());
        assert!(handle_preset_picker_key(&tab, &mut model).is_none());
        let picker = model.preset_picker.as_mut().unwrap();
        assert!(picker.details_open());
        assert!(picker.pick(0).is_none());
        assert!(picker.pick(0).is_none());
        assert_eq!(picker.cursor, 1);
        assert!(handle_preset_picker_key(&esc, &mut model).is_none());
        assert_eq!(model.sheet_to_render(), Some(ModalLayer::Preset));
        assert!(!model.preset_picker.as_ref().unwrap().details_open());
        let save = handle_preset_picker_key(&enter, &mut model).unwrap();
        assert_eq!(model.sheet_to_render(), Some(ModalLayer::Settings));
        let picker = model.settings_picker().unwrap();
        assert_eq!(picker.filter.text(), "Default");
        assert_eq!(picker.selected_field_id().as_deref(), Some("presetDefault"));
        assert_eq!(picker.pending_preset_id(), Some("minimal"));
        assert!(matches!(&picker.default_preset, DefaultPreset::Named(name) if name == "Standard"));

        assert_eq!(
            save.values.as_ref().unwrap()["user"]["fields"]["presetDefault"]["desired"],
            "minimal"
        );
        apply(
            &mut model,
            kind::CONFIG_SAVE_RESULT,
            json!({"requestId":save.request_id, "sessionId": save.session_id, "generation": save.generation,"saved":{},"outcome":"error","text":"Could not save"}),
        );
        let picker = model.settings_picker().unwrap();
        assert_eq!(picker.pending_preset_id(), None);
        assert_eq!(model.toast().unwrap().0.text, "Could not save");
        assert!(matches!(&picker.default_preset, DefaultPreset::Named(name) if name == "Standard"));
        assert_eq!(model.sheet_to_render(), Some(ModalLayer::Settings));
    }
    #[test]
    fn settings_paste_goes_to_the_search_line_and_never_the_composer() {
        let mut model = TimelineModel::new();
        model.settings_picker = Some(SettingsPicker::from_payload(&settings_payload(3)).unwrap());
        let mut textarea = TextArea::new();
        handle_paste("field\n-2\t", &mut textarea, &mut model);
        let picker = model.settings_picker().unwrap();
        assert!(picker.filter_focused());
        assert_eq!(picker.filter.text(), "field-2", "控制字符/换行被剔除");
        assert_eq!(picker.selected_field_id().as_deref(), Some("field-2"));
        assert!(textarea.text().is_empty(), "粘贴绝不流入 composer");

        // Ctrl+V 探针：文本走同一条安全粘贴；图片类型零消费。
        let mut model = TimelineModel::new();
        model.settings_picker = Some(SettingsPicker::from_payload(&settings_payload(3)).unwrap());
        apply_paste_probe(
            &mut textarea,
            &mut model,
            PasteProbeOutcome::Text("field-1".into()),
        );
        assert_eq!(model.settings_picker().unwrap().filter.text(), "field-1");
        apply_paste_probe(
            &mut textarea,
            &mut model,
            PasteProbeOutcome::Image(ProbeImage {
                media_type: "image/png".into(),
                data: vec![0x89, 0x50],
            }),
        );
        assert_eq!(
            model.settings_picker().unwrap().filter.text(),
            "field-1",
            "图片不进入查询"
        );
        assert!(textarea.text().is_empty());
    }

    #[test]
    fn login_details_start_at_the_top_scroll_by_keys_and_wheel_and_restore_on_close() {
        let mut payload = login_payload(12);
        payload["list"]["rows"][0]["label"] = json!(format!(
            "{}（确保详情超过一屏，必须滚动才能读完）",
            "一个非常非常长的登录目标名称，".repeat(4)
        ));
        payload["list"]["rows"][0]["detail"] =
            json!("method-with-a-very-long-description-that-wraps-inside-the-panel");
        let mut model = TimelineModel::new();
        model.login = Some(LoginModal::from_payload(&payload).unwrap());
        let area = base(70, 12);
        draw_login(&mut model, area);
        // 先把列表窗口滚开（模拟用户此前用滚轮看过别处）。
        scroll(&mut model, true, 5);
        draw_login(&mut model, area);
        let list_viewport = model.login().unwrap().viewport;
        // 打开详情：从正文起点开始（不是沿用列表的旧锚点）。
        handle_login_key(
            &KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
            &mut model,
        );
        let top = draw_login(&mut model, area);
        assert!(
            flat_text(&top).contains("名称"),
            "详情从正文起点显示: {top:?}"
        );
        // 首帧尚无窗口事实 → 底栏给滚动键；下一帧起给真实位置区间。
        assert!(
            flat_text(&top).contains("PgUp/PgDn"),
            "详情底栏给滚动键: {top:?}"
        );
        let top = draw_login(&mut model, area);
        assert!(flat_text(&top).contains("▏"), "详情下方还有内容: {top:?}");
        // ↓ 与 PgDn 推进阅读窗口，底栏区间随之移动。
        for _ in 0..6 {
            handle_login_key(
                &KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
                &mut model,
            );
        }
        handle_login_key(
            &KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
            &mut model,
        );
        let scrolled = draw_login(&mut model, area);
        assert!(
            flat_text(&scrolled).contains("method-with") || flat_text(&scrolled).contains("完整"),
            "滚动后能看到后面的详情内容: {scrolled:?}"
        );
        assert!(
            model.login().unwrap().details_viewport.anchor() > 0,
            "阅读窗口前进了"
        );
        // 滚轮同样能滚详情。
        let before = model.login().unwrap().details_viewport.anchor();
        let body = model.sheet.layout.body;
        let wheel = MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: body.x,
            row: body.y,
            modifiers: KeyModifiers::NONE,
        };
        handle_login_picker_mouse(&wheel, &mut model);
        assert!(
            model.login().unwrap().details_viewport.anchor() < before,
            "滚轮滚动详情"
        );
        // Esc 返回：列表窗口与选中原样恢复。
        handle_login_key(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut model);
        assert!(model.login().unwrap().details.is_none());
        assert_eq!(model.login().unwrap().viewport, list_viewport);
        assert!(!model.login().unwrap().closed);
    }

    #[test]
    fn model_and_settings_details_start_at_the_top_after_list_scrolling() {
        let mut model = TimelineModel::new();
        model.model_picker = Some(ModelPicker::from_payload(&reasoning_payload(30)).unwrap());
        let area = base(70, 12);
        draw_model(&mut model, area);
        scroll(&mut model, true, 8);
        draw_model(&mut model, area);
        handle_model_picker_key(
            &KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
            &mut model,
        );
        assert_eq!(model.model_picker().unwrap().details_viewport.anchor(), 0);
        draw_model(&mut model, area);
        assert_eq!(
            model.model_picker().unwrap().details_viewport.anchor(),
            0,
            "详情从正文起点（不沿用列表旧锚点）"
        );

        let mut model = TimelineModel::new();
        model.settings_picker = Some(SettingsPicker::from_payload(&settings_payload(30)).unwrap());
        draw_settings(&mut model, area);
        scroll(&mut model, true, 8);
        draw_settings(&mut model, area);
        handle_settings_picker_key(
            &KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
            &mut model,
        );
        assert_eq!(
            model.settings_picker().unwrap().details_viewport.anchor(),
            0
        );
        draw_settings(&mut model, area);
        assert_eq!(
            model.settings_picker().unwrap().details_viewport.anchor(),
            0,
            "设置详情也从正文起点"
        );
    }

    #[test]
    fn scoped_sheet_more_and_outside_use_rendered_geometry() {
        let shared = SharedState::new();
        let mut editor = TextArea::new();
        let mut model = TimelineModel::new();
        model.model_picker = Some(ModelPicker::from_payload(&model_payload(6)).unwrap());
        draw_model(&mut model, base(100, 32));
        let click = |x, y| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        };
        let more = model.sheet.more;
        assert!(model.handle_sheet_mouse(&click(more.x, more.y)).is_some());
        assert!(flat_text(&draw_model(&mut model, base(100, 32))).contains("Ctrl+O"));
        handle_key(
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &shared,
            &mut editor,
            &mut model,
        );
        assert!(model.model_picker().is_some());
        for ch in ['a', '?'] {
            handle_key(
                &KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
                &shared,
                &mut editor,
                &mut model,
            );
        }
        assert_eq!(model.model_picker().unwrap().filter.text(), "a?");
        assert!(model.sheet.help.is_none());
        assert!(model.handle_sheet_mouse(&click(0, 0)).is_some());
        assert!(model.model_picker().is_none());

        let mut model = TimelineModel::new();
        model.login = LoginModal::from_payload(&json!({
            "revision": 2, "phase": "completing", "completing": {
                "message": "Saving account credentials", "canCancel": false
            }
        }));
        draw_login(&mut model, base(80, 24));
        assert!(model.handle_sheet_mouse(&click(0, 0)).is_some());
        assert!(model.login().is_some());
        for key in [
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        ] {
            handle_key(&key, &shared, &mut editor, &mut model);
        }
        assert!(shared.sink.lock().unwrap().drain().is_empty());
        assert!(model.login().is_some());
    }

    #[test]
    fn narrow_settings_and_model_panels_keep_status_and_step_hints() {
        // 44 列：settings 的保存位置行与必要键位都在，且仍有一行列表。
        let mut model = TimelineModel::new();
        model.settings_picker = Some(SettingsPicker::from_payload(&settings_payload(6)).unwrap());
        let rows = draw_settings(&mut model, base(44, 24));
        let text = flat_text(&rows);
        assert!(text.contains("[默认]"), "窄窗保留保存位置: {rows:?}");
        assert!(
            text.contains("Space/Enter"),
            "窄窗保留 左右键提示: {rows:?}"
        );
        assert!(text.contains("?"), "窄窗保留帮助提示: {rows:?}");
        assert!(
            flat_text(&rows).contains("设置00"),
            "窄窗至少保留一行字段: {rows:?}"
        );

        // 44 列 effort 子阶段：路由链（provider/model/effort 身份）与键位都在。
        let mut model = TimelineModel::new();
        model.model_picker = Some(ModelPicker::from_payload(&reasoning_payload(20)).unwrap());
        let rows = draw_model(&mut model, base(44, 24));
        let text = flat_text(&rows);
        assert!(text.contains("已选"), "窄窗保留 effort 路由身份: {rows:?}");
        assert!(text.contains("provider-a"), "{rows:?}");
        assert!(text.contains("Enter") && text.contains("Esc"), "{rows:?}");
        assert!(
            flat_text(&rows).contains("Effort"),
            "窄窗至少保留一行候选项: {rows:?}"
        );

        // 窄且矮（44x20）：compact 键位 + 换行分段的身份行，仍保住状态/提示/字段。
        let mut model = TimelineModel::new();
        model.settings_picker = Some(SettingsPicker::from_payload(&settings_payload(6)).unwrap());
        let rows = draw_settings(&mut model, base(44, 20));
        let text = flat_text(&rows);
        assert!(text.contains("[默认]"), "{rows:?}");
        assert!(
            text.contains("?更多") && text.contains("Space/Enter"),
            "{rows:?}"
        );
        assert!(text.contains("设置00"), "{rows:?}");
        let mut model = TimelineModel::new();
        model.model_picker = Some(ModelPicker::from_payload(&reasoning_payload(20)).unwrap());
        let rows = draw_model(&mut model, base(44, 20));
        let text = flat_text(&rows);
        assert!(
            text.contains("已选") && text.contains("provider-a"),
            "{rows:?}"
        );
        assert!(text.contains("Enter") && text.contains("Esc"), "{rows:?}");
        assert!(text.contains("Effort"), "{rows:?}");

        // 高度不足（80x12）：钉底优先保状态与操作提示，列表仍至少一行。
        let mut model = TimelineModel::new();
        model.settings_picker = Some(SettingsPicker::from_payload(&settings_payload(6)).unwrap());
        let rows = draw_settings(&mut model, base(80, 12));
        let text = flat_text(&rows);
        assert!(text.contains("用户默认"), "{rows:?}");
        assert!(
            text.contains("?更多") && text.contains("Space/Enter"),
            "{rows:?}"
        );
        assert!(
            flat_text(&rows).contains("设置00"),
            "矮窗至少保留一行字段: {rows:?}"
        );
    }

    #[test]
    fn ctrl_home_after_wheel_jumps_immediately_and_enter_does_not_ask_for_another_confirmation() {
        // login：滚轮把选中滚出屏幕后，gg 立即跳首并让窗口跟随，Enter 直接执行。
        let mut model = TimelineModel::new();
        model.login = Some(LoginModal::from_payload(&login_payload(30)).unwrap());
        draw_login(&mut model, base(80, 24));
        scroll(&mut model, true, 10);
        draw_login(&mut model, base(80, 24));
        assert!(!model.login().unwrap().viewport.following());
        for _ in 0..2 {
            handle_login_key(
                &KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL),
                &mut model,
            );
        }
        assert!(model.login().unwrap().viewport.following(), "gg 让窗口跟随");
        assert_eq!(model.login().unwrap().cursor.cursor(), 0);
        let actions = handle_login_key(
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &mut model,
        );
        assert_eq!(actions.len(), 1, "gg 后 Enter 直接执行");
        assert_eq!(actions[0].row_id.as_deref(), Some("target-0"));

        // settings：同样立即生效（bool 行 Enter = 切换，不再多一次显露确认）。
        let mut model = TimelineModel::new();
        model.settings_picker = Some(SettingsPicker::from_payload(&settings_payload(30)).unwrap());
        handle_settings_picker_key(
            &KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
            &mut model,
        );
        draw_settings(&mut model, base(80, 24));
        scroll(&mut model, true, 10);
        draw_settings(&mut model, base(80, 24));
        for _ in 0..2 {
            handle_settings_picker_key(
                &KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL),
                &mut model,
            );
        }
        assert!(model.settings_picker().unwrap().viewport.following());
        let actions = handle_settings_picker_key(
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &mut model,
        );
        assert_eq!(actions.len(), 1, "gg 后 Enter 直接写入");
        assert_eq!(actions[0].r#type, "config-save");
        assert_eq!(
            actions[0]
                .values
                .as_ref()
                .unwrap()
                .get("user")
                .and_then(|scope| scope.get("fields"))
                .and_then(|fields| fields.get("field-0"))
                .and_then(|field| field.get("desired"))
                .and_then(crate::dto::JsonValue::as_bool),
            Some(true)
        );

        // effort 子阶段：gg 跳首、G 跳尾，均立即跟随；Enter 直接应用。
        let mut model = TimelineModel::new();
        model.model_picker = Some(ModelPicker::from_payload(&reasoning_payload(30)).unwrap());
        draw_model(&mut model, base(80, 24));
        scroll(&mut model, true, 10);
        draw_model(&mut model, base(80, 24));
        for _ in 0..2 {
            handle_model_picker_key(
                &KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
                &mut model,
            );
        }
        assert!(model.model_picker().unwrap().viewport.following());
        let actions = handle_model_picker_key(
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &mut model,
        );
        assert_eq!(actions.len(), 1, "gg 后 Enter 直接应用");
        assert_eq!(actions[0].reasoning_effort.as_deref(), Some("e0"));

        let mut model = TimelineModel::new();
        model.model_picker = Some(ModelPicker::from_payload(&reasoning_payload(30)).unwrap());
        draw_model(&mut model, base(80, 24));
        scroll(&mut model, true, 10);
        draw_model(&mut model, base(80, 24));
        handle_model_picker_key(
            &KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT),
            &mut model,
        );
        assert!(model.model_picker().unwrap().viewport.following());
        let actions = handle_model_picker_key(
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &mut model,
        );
        assert_eq!(actions.len(), 1, "G 后 Enter 直接应用");
        assert_eq!(actions[0].reasoning_effort, None, "G selects Auto");
    }
}

#[cfg(test)]
mod usage_and_status_hover_tests {
    //! `/usage` 只读面板与 Fullscreen 状态项悬停：命中几何来自渲染层发布的
    //! 同一份单行布局；摘要只拼真实快照值。

    use super::*;
    use crate::status_hover::StatusGroup;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
    use unicode_width::UnicodeWidthStr;

    fn model_with_status(items: &[&str], values: serde_json::Value) -> TimelineModel {
        let mut model = TimelineModel::new();
        model.screen_mode = ScreenMode::Fullscreen;
        for id in items {
            model.status_items.insert((*id).to_string(), true);
        }
        model.status_snapshot = Some(StatusSnapshot {
            revision: 1,
            as_of_seq: 1,
            values: values.as_object().cloned().unwrap_or_default(),
        });
        model
    }

    fn mouse(column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Moved,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn hover_text(model: &mut TimelineModel, label: &str) -> String {
        let mut editor = TextArea::new();
        let screen = rendered_text(model, &mut editor, 200, 34);
        let (row, line) = screen
            .lines()
            .collect::<Vec<_>>()
            .into_iter()
            .enumerate()
            .rev()
            .find(|(_, line)| line.contains(label))
            .expect("visible status field");
        let column = line[..line.find(label).unwrap()].chars().count() as u16;
        dispatch_composer_mouse(
            model,
            mouse(column, row as u16),
            &mut editor,
            &TextAreaState::default(),
        );
        rendered_text(model, &mut editor, 200, 34)
    }

    #[test]
    fn status_bar_view_is_single_line_with_group_hits() {
        let model = model_with_status(
            &["turns", "steps", "context", "inputTokens", "outputTokens"],
            serde_json::json!({
                "turns": 4, "steps": 9,
                "contextPct": 28, "contextUsed": 281000, "contextMax": 1048576,
                "inputTokens": 1200, "outputTokens": 3400
            }),
        );
        let view = model.status_bar_view(200);
        let line = view.line.expect("visible status line");
        let text = line.to_string();
        assert_eq!(model.status_bar_rows(200), 1, "单行，不再拆两行");
        assert!(UnicodeWidthStr::width(text.as_str()) <= 200);
        let groups: Vec<StatusGroup> = view.hits.iter().map(|hit| hit.group).collect();
        assert_eq!(
            groups,
            vec![
                StatusGroup::Progress,
                StatusGroup::Progress,
                StatusGroup::Usage,
                StatusGroup::Usage,
                StatusGroup::Usage
            ]
        );
        let line_w = UnicodeWidthStr::width(text.as_str());
        assert!(view.hits.iter().all(|hit| hit.range.end <= line_w));
        let truncated = model.status_bar_view(18);
        let text = truncated.line.unwrap().to_string();
        assert!(text.ends_with('…'), "超宽末尾省略：{text}");
        assert!(UnicodeWidthStr::width(text.as_str()) <= 18);
    }

    #[test]
    fn status_hover_yields_to_usage_and_does_not_return_until_motion() {
        let mut model = model_with_status(
            &["turns", "context", "inputTokens"],
            serde_json::json!({
                "turns": 4, "steps": 2,
                "contextPct": 28, "inputTokens": 1200, "outputTokens": 3400
            }),
        );
        let screen = hover_text(&mut model, "4 ");
        assert!(
            screen.replace(' ', "").contains("进度") && screen.contains("/usage"),
            "{screen}"
        );
        model.open_usage();
        rendered_text(&mut model, &mut TextArea::new(), 200, 34);
        model.close_usage();
        let screen = rendered_text(&mut model, &mut TextArea::new(), 200, 34);
        assert!(!screen.contains("/usage"), "{screen}");
    }

    #[test]
    fn shift_g_scrolls_usage_to_the_end_and_plain_g_returns_home() {
        let mut model = TimelineModel::new();
        model.open_usage();
        handle_usage_key(
            &KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT),
            &mut model,
        );
        let modal = model.usage_modal().unwrap();
        assert!(modal.scroll > 0, "Shift+G real key reaches End");
        handle_usage_key(
            &KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
            &mut model,
        );
        assert_eq!(model.usage_modal().unwrap().scroll, 0);
    }

    #[test]
    fn statusline_provider_shows_session_details() {
        let mut model = model_with_status(
            &["model", "provider"],
            serde_json::json!({"model": "deepseek-flash", "provider": "deepseek-official"}),
        );
        let screen = hover_text(&mut model, "deepseek-official");
        assert!(
            screen.contains("/statusline") && !screen.contains("/model"),
            "{screen}"
        );
    }

    #[test]
    fn statusline_model_hover_omits_unreported_provider_and_effort() {
        let mut model =
            model_with_status(&["model"], serde_json::json!({ "model": "demo-3.0-flash" }));
        let screen = hover_text(&mut model, "demo-3.0-flash");
        assert!(
            !screen.contains("provider") && !screen.contains("推理"),
            "{screen}"
        );
        assert!(screen.contains("/model"), "{screen}");
    }

    #[test]
    fn usage_modal_opens_from_the_control_event_and_scrolls_with_keyboard() {
        let mut model = TimelineModel::new();
        model.apply(&PresentationEvent::new(
            0xffff_ffff,
            kind::USAGE,
            serde_json::json!({}),
        ));
        assert!(model.usage_open());
        handle_usage_key(
            &KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
            &mut model,
        );
        assert!(model.usage_modal().unwrap().scroll > 0);
        handle_usage_key(
            &KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
            &mut model,
        );
        assert_eq!(model.usage_modal().unwrap().scroll, 0);
        handle_usage_key(
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
            &mut model,
        );
        assert!(model.usage_open(), "非滚动键不关闭面板");
        handle_usage_key(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut model);
        assert!(!model.usage_open());
    }

    #[test]
    fn minimal_never_uses_status_hover_geometry() {
        let mut model = model_with_status(&["turns"], serde_json::json!({ "turns": 2 }));
        model.screen_mode = ScreenMode::Minimal;
        let screen = hover_text(&mut model, "2 ");
        assert!(!screen.contains("/usage"), "{screen}");
    }
}

#[cfg(test)]
mod status_hover_render_lifecycle_tests {
    //! 真实 `render_frame` 驱动的 Statusline 悬停生命周期：
    //! 绘制 → 鼠标移动 → 下一帧 → 快照刷新 → 再帧 → 移开/@ 菜单/resize/切会话。
    //! 断言用户可见的底栏行，而不是只调用内部命中 helper。

    use super::*;
    use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};
    use ratatui::backend::{Backend, WindowSize};
    use ratatui::buffer::{Buffer, Cell};

    struct FrameBuf {
        buf: Buffer,
        cursor: Option<ratatui::layout::Position>,
    }

    impl FrameBuf {
        fn new(width: u16, height: u16) -> Self {
            Self {
                buf: Buffer::empty(Rect::new(0, 0, width, height)),
                cursor: None,
            }
        }

        fn resize(&mut self, width: u16, height: u16) {
            self.buf = Buffer::empty(Rect::new(0, 0, width, height));
            self.cursor = None;
        }

        fn row_text(&self, y: u16) -> String {
            if y >= self.buf.area.height {
                return String::new();
            }
            let mut text = String::new();
            for x in 0..self.buf.area.width {
                text.push_str(self.buf[(x, y)].symbol());
            }
            text
        }
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region(buf: &mut Buffer, region: std::ops::Range<u16>, n: u16, down: bool) {
        let width = buf.area.width as usize;
        let start = (width * region.start.min(buf.area.height) as usize).min(buf.content.len());
        let end = (width * region.end.min(buf.area.height) as usize).min(buf.content.len());
        let cells = width * n as usize;
        if end <= start || cells == 0 {
            return;
        }
        if cells >= end - start {
            for cell in &mut buf.content[start..end] {
                *cell = Cell::default();
            }
        } else if down {
            buf.content[start..end].rotate_right(cells);
            for cell in &mut buf.content[start..start + cells] {
                *cell = Cell::default();
            }
        } else {
            buf.content[start..end].rotate_left(cells);
            for cell in &mut buf.content[end - cells..end] {
                *cell = Cell::default();
            }
        }
    }

    impl Backend for FrameBuf {
        type Error = std::io::Error;

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_up(
            &mut self,
            region: std::ops::Range<u16>,
            n: u16,
        ) -> std::io::Result<()> {
            scroll_region(&mut self.buf, region, n, false);
            Ok(())
        }
        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_down(
            &mut self,
            region: std::ops::Range<u16>,
            n: u16,
        ) -> std::io::Result<()> {
            scroll_region(&mut self.buf, region, n, true);
            Ok(())
        }
        fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a Cell)>,
        {
            self.cursor = None;
            for (x, y, cell) in content {
                if x < self.buf.area.width && y < self.buf.area.height {
                    self.buf[(x, y)] = cell.clone();
                }
            }
            Ok(())
        }
        fn hide_cursor(&mut self) -> std::io::Result<()> {
            self.cursor = None;
            Ok(())
        }
        fn show_cursor(&mut self) -> std::io::Result<()> {
            Ok(())
        }
        fn get_cursor_position(&mut self) -> std::io::Result<ratatui::layout::Position> {
            Ok(self.cursor.unwrap_or(ratatui::layout::Position::ORIGIN))
        }
        fn set_cursor_position<P: Into<ratatui::layout::Position>>(
            &mut self,
            position: P,
        ) -> std::io::Result<()> {
            self.cursor = Some(position.into());
            Ok(())
        }
        fn size(&self) -> std::io::Result<ratatui::layout::Size> {
            Ok(self.buf.area.as_size())
        }
        fn window_size(&mut self) -> std::io::Result<WindowSize> {
            Ok(WindowSize {
                columns_rows: self.buf.area.as_size(),
                pixels: ratatui::layout::Size::new(0, 0),
            })
        }
        fn clear(&mut self) -> std::io::Result<()> {
            Ok(())
        }
        fn clear_region(&mut self, area: ClearType) -> std::io::Result<()> {
            match area {
                ClearType::All => self.clear(),
                _ => Err(std::io::Error::other(format!(
                    "clear_type [{area:?}] not supported with this backend"
                ))),
            }
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl std::io::Write for FrameBuf {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn model_with_turns(turns: u64) -> TimelineModel {
        let mut model = TimelineModel::new();
        model.screen_mode = ScreenMode::Fullscreen;
        model.status_items.insert("turns".to_string(), true);
        model.status_items.insert("context".to_string(), true);
        model.status_snapshot = Some(StatusSnapshot {
            revision: 1,
            as_of_seq: 1,
            values: serde_json::json!({
                "turns": turns, "steps": 2, "contextPct": 28
            })
            .as_object()
            .cloned()
            .unwrap_or_default(),
        });
        model
    }

    fn render(
        terminal: &mut crate::terminal::Terminal<FrameBuf>,
        model: &mut TimelineModel,
        textarea: &mut TextArea,
        state: &mut TextAreaState,
    ) {
        render_frame(terminal, model, textarea, state, true).unwrap();
    }

    fn minimal_busy_model(permission: &str, model_name: &str) -> TimelineModel {
        let mut model = model_with_turns(1);
        model.screen_mode = ScreenMode::Minimal;
        let snapshot = model.status_snapshot.as_mut().expect("snapshot");
        snapshot
            .values
            .insert("permission".into(), serde_json::json!(permission));
        snapshot
            .values
            .insert("model".into(), serde_json::json!(model_name));
        model.status = AgentStatus::Running;
        model
    }

    fn minimal_busy_with_approval(permission: &str, model_name: &str) -> TimelineModel {
        let mut model = minimal_busy_model(permission, model_name);
        model.apply(&PresentationEvent::new(
            2,
            kind::APPROVAL_REQUEST,
            serde_json::json!({"requestId":"ap-test","revision":1, "callId": "call-parked", "toolName": "bash" }),
        ).with_control(true));
        model
    }

    fn composer_top_y(terminal: &crate::terminal::Terminal<FrameBuf>) -> Option<u16> {
        (0..terminal.backend().buf.area.height)
            .find(|y| terminal.backend().row_text(*y).contains("────"))
    }

    fn composer_border(terminal: &crate::terminal::Terminal<FrameBuf>) -> String {
        let Some(top_y) = composer_top_y(terminal) else {
            return String::new();
        };
        let info_y = top_y.saturating_add(2);
        if info_y < terminal.backend().buf.area.height {
            terminal.backend().row_text(info_y)
        } else {
            String::new()
        }
    }

    /// `row_text` keeps a blank cell for each wide-character continuation and
    /// leaves the underlying border glyph there; compare the user-visible
    /// glyph stream instead of those padding/decoration cells.
    fn condensed(text: &str) -> String {
        text.chars()
            .filter(|ch| !ch.is_whitespace() && !matches!(ch, '─' | '│' | '╰' | '╯' | '╭' | '╮'))
            .collect()
    }

    fn frame_text(terminal: &crate::terminal::Terminal<FrameBuf>) -> String {
        (0..terminal.backend().buf.area.height)
            .map(|y| terminal.backend().row_text(y))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn moved(column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Moved,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn mouse_on(terminal: &crate::terminal::Terminal<FrameBuf>, label: &str) -> MouseEvent {
        (0..terminal.backend().buf.area.height)
            .rev()
            .find_map(|y| {
                let row = terminal.backend().row_text(y);
                row.find(label)
                    .map(|x| moved(row[..x].chars().count() as u16, y))
            })
            .unwrap_or_else(|| panic!("missing {label}: {}", frame_text(terminal)))
    }

    fn model_with_model_status() -> TimelineModel {
        let mut model = TimelineModel::new();
        model.screen_mode = ScreenMode::Fullscreen;
        model.status_items.insert("model".to_string(), true);
        model.status_snapshot = Some(StatusSnapshot {
            revision: 1,
            as_of_seq: 1,
            values: serde_json::json!({
                "model": "deepseek-flash",
                "provider": "deepseek-official",
                "reasoningEffort": "low"
            })
            .as_object()
            .cloned()
            .unwrap_or_default(),
        });
        model
    }

    #[test]
    fn duplicate_status_fields_anchor_to_their_own_cells_without_covering_the_draft() {
        let mut model = model_with_model_status();
        model.status_items.insert("context".into(), true);
        model.status_snapshot.as_mut().unwrap().values.extend(
            serde_json::json!({"contextPct": 62, "contextUsed": 6200, "contextMax": 10000})
                .as_object()
                .unwrap()
                .clone(),
        );
        let mut textarea = TextArea::new();
        let draft = format!("{} DRAFT-TAIL", "1234567890".repeat(12));
        textarea.set_text(&draft);
        textarea.set_cursor(draft.len());
        let mut state = TextAreaState::default();
        let mut terminal = crate::terminal::Terminal::new(FrameBuf::new(160, 32)).unwrap();
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let input = model.composer_ta_rect().unwrap();
        let initial_draft = terminal.backend().row_text(input.y);
        let cursor = terminal.backend().cursor;
        assert!(initial_draft.contains("DRAFT-TAIL"));
        let model_rows = (0..32)
            .filter(|&row| terminal.backend().row_text(row).contains("deepseek-flash"))
            .collect::<Vec<_>>();
        assert_eq!(model_rows.len(), 2, "{}", frame_text(&terminal));
        let footer_row = model_rows[0];
        let status_row = model_rows[1];

        let clean_footer = terminal.backend().row_text(footer_row);
        let clean_status = terminal.backend().row_text(status_row);
        let mut mismatches = Vec::new();
        for (row, field, label, detail) in [
            (status_row, &clean_status, "deepseek-flash", "/model"),
            (footer_row, &clean_footer, "deepseek-flash", "/model"),
            (status_row, &clean_status, "▓▓▓", "/usage"),
            (footer_row, &clean_footer, "ctx 62%", "/usage"),
        ] {
            let start = field
                .find(label)
                .unwrap_or_else(|| panic!("{label}: {field}"));
            let column = field[..start].chars().count();
            dispatch_composer_mouse(
                &mut model,
                moved(column as u16 + 1, row),
                &mut textarea,
                &state,
            );
            render(&mut terminal, &mut model, &mut textarea, &mut state);
            let screen = frame_text(&terminal);
            assert!(screen.contains(detail), "{screen}");
            let (tip_x, tip_bottom) = (0..32)
                .find_map(|y| {
                    terminal
                        .backend()
                        .row_text(y)
                        .chars()
                        .position(|ch| ch == '╰')
                        .map(|x| (x, y + 1))
                })
                .expect("tooltip bottom border");
            if tip_x > column + label.len() || tip_bottom != row {
                mismatches.push(format!("{label} on row {row} at {column}, tooltip x={tip_x} bottom={tip_bottom}, input={input:?}"));
            }
            assert_eq!(terminal.backend().cursor, cursor);
            assert_eq!(&terminal.backend().row_text(row), field);
        }
        assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    }

    #[test]
    fn composer_status_has_ordered_hits_and_anchors_context_tooltip() {
        let mut model = model_with_model_status();
        model.session_id = Some("status-fixture".into());
        model.generation = Some(1);
        model.status_items.clear();
        let snapshot = model.status_snapshot.as_mut().unwrap();
        snapshot.values.extend(
            serde_json::json!({
                "permissionSandbox": "danger-full-access", "contextPct": 91,
                "contextUsed": 9100, "contextMax": 10000
            })
            .as_object()
            .unwrap()
            .clone(),
        );
        model.apply(
            &PresentationEvent::new(
                1,
                kind::AGENT_PRESET,
                serde_json::json!({
                    "name": "Default pack", "locked": false, "isDefault": true
                }),
            )
            .with_control(true),
        );
        assert!(
            !model
                .composer_info_spans(80)
                .iter()
                .any(|span| span.content.contains("Default pack"))
        );
        model.apply(
            &PresentationEvent::new(
                2,
                kind::AGENT_PRESET,
                serde_json::json!({
                    "name": "Review pack", "locked": false, "isDefault": false
                }),
            )
            .with_control(true),
        );
        model.apply(
            &PresentationEvent::new(
                3,
                kind::SUBMISSION_QUEUE,
                serde_json::json!({"items": [{
                    "id": "q1", "kind": "prompt", "state": "queued", "summary": "queued input"
                }]}),
            )
            .with_control(true),
        );
        assert!(model.queue_open() && !model.queue_has_keyboard());
        let mut textarea = TextArea::new();
        let mut state = TextAreaState::default();
        let mut terminal = crate::terminal::Terminal::new(FrameBuf::new(80, 24)).unwrap();
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let mouse = mouse_on(&terminal, "ctx 91%");
        let footer = terminal.backend().row_text(mouse.row);
        let mut previous = 0;
        for label in ["Review pack", "deepseek-flash", "low", "ctx 91%"] {
            previous += footer[previous..].find(label).expect(&footer) + label.len();
        }
        dispatch_composer_mouse(&mut model, mouse, &mut textarea, &state);
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let screen = frame_text(&terminal);
        assert!(
            screen.contains("/usage") && screen.contains("9.1K"),
            "{screen}"
        );
        assert_eq!(terminal.backend().row_text(mouse.row), footer);

        let preset = mouse_on(&terminal, "Review pack");
        let shared = SharedState::new();
        runtime::dispatch_chat_mouse(&mut model, preset, &mut textarea, &state, &shared);
        assert!(shared.sink.lock().unwrap().is_empty());
        let click = MouseEvent {
            kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
            ..preset
        };
        runtime::dispatch_chat_mouse(&mut model, click, &mut textarea, &state, &shared);
        let actions = shared.sink.lock().unwrap().drain();
        let [action] = actions.as_slice() else {
            panic!("clicking the footer preset must open one picker");
        };
        assert_eq!(action.r#type, "agent-preset-open");
        assert_eq!(action.session_id.as_deref(), Some("status-fixture"));
    }

    #[test]
    fn real_statusline_model_hover_shows_provider_effort_and_model_switch() {
        let mut model = model_with_model_status();
        let mut textarea = TextArea::new();
        let mut state = TextAreaState::default();
        let mut terminal = crate::terminal::Terminal::new(FrameBuf::new(140, 30)).unwrap();

        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let mouse = mouse_on(&terminal, "deepseek-flash");
        dispatch_composer_mouse(&mut model, mouse, &mut textarea, &state);
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let screen = frame_text(&terminal);
        assert!(screen.contains("deepseek-flash"), "{screen}");
        assert!(screen.contains("deepseek-official"), "{screen}");
        assert!(screen.contains("low"), "{screen}");
        assert!(screen.contains("/model"), "{screen}");
        assert!(
            !screen.contains("/statusline"),
            "模型悬停不再是 /statusline 组摘要：{screen}"
        );

        // 周期快照刷新（真实控制事件）：同一命中项保留，摘要显示新值。
        model.apply(&PresentationEvent::new(
            0xffff_ffff,
            kind::STATUS_SNAPSHOT,
            serde_json::json!({
                "revision": 2, "asOfSeq": 2,
                "values": {
                    "model": "deepseek-flash",
                    "provider": "deepseek-backup",
                    "reasoningEffort": "high"
                }
            }),
        ));
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let screen = frame_text(&terminal);
        assert!(screen.contains("deepseek-backup"), "{screen}");
        assert!(screen.contains("high"), "{screen}");
        assert!(screen.contains("/model"), "{screen}");

        // 指针移开：悬浮气泡消失。
        dispatch_composer_mouse(&mut model, moved(0, 0), &mut textarea, &state);
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let screen = frame_text(&terminal);
        assert!(!screen.contains("/model"), "移开后摘要消失：{screen}");
    }

    #[test]
    fn real_frames_keep_hover_through_snapshots_and_clear_on_leave_menu_resize_and_switch() {
        let mut model = model_with_turns(4);
        let mut textarea = TextArea::new();
        let mut state = TextAreaState::default();
        let mut terminal = crate::terminal::Terminal::new(FrameBuf::new(100, 30)).unwrap();

        // 1) 真实首帧：渲染层发布命中几何；没有鼠标移动时不得伪造摘要。
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        assert!(
            !frame_text(&terminal).contains("/usage"),
            "无鼠标时不显示悬停摘要"
        );
        let mouse = mouse_on(&terminal, "4 ");
        dispatch_composer_mouse(&mut model, mouse, &mut textarea, &state);
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let screen = frame_text(&terminal);
        assert!(
            screen.contains("/usage") && screen.contains("4"),
            "悬停气泡必须经真实帧可见：{screen}"
        );

        // 2) 快照周期刷新 + 下一帧：同 id、同坐标，气泡不闪断且显示新值。
        model.apply(&PresentationEvent::new(
            0xffff_ffff,
            kind::STATUS_SNAPSHOT,
            serde_json::json!({
                "revision": 2, "asOfSeq": 2,
                "values": { "turns": 5, "steps": 2, "contextPct": 31 }
            }),
        ));
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let screen = frame_text(&terminal);
        assert!(
            screen.contains("5") && screen.contains("/usage"),
            "快照刷新后同一悬停项保留并更新值：{screen}"
        );

        // 3) 鼠标移开 + 下一帧：气泡消失。
        dispatch_composer_mouse(&mut model, moved(0, 0), &mut textarea, &state);
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let screen = frame_text(&terminal);
        assert!(!screen.contains("/usage"), "移开后摘要消失：{screen}");

        // 4) 重新悬停，@ 文件补全打开：重要状态优先，气泡让位。
        let mouse = mouse_on(&terminal, "5 ");
        dispatch_composer_mouse(&mut model, mouse, &mut textarea, &state);
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        assert!(frame_text(&terminal).contains("/usage"));
        textarea.set_text("@x");
        textarea.set_cursor(2);
        let action = model.update_file_reference(&textarea).expect("file query");
        model.apply(&PresentationEvent::new(
            0xffff_ffff,
            kind::FILE_REFERENCE_RESULTS,
            serde_json::json!({
                "revision": action.revision,
                "candidates": [{ "path": "src/main.rs", "kind": "file" }]
            }),
        ));
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let screen = frame_text(&terminal);
        assert!(!screen.contains("/usage"), "@ 菜单打开时气泡让位：{screen}");

        // 关闭 @ 菜单，重新悬停。
        textarea.set_text("");
        textarea.set_cursor(0);
        model.update_file_reference(&textarea);
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let mouse = mouse_on(&terminal, "5 ");
        dispatch_composer_mouse(&mut model, mouse, &mut textarea, &state);
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        assert!(frame_text(&terminal).contains("/usage"));

        // 5) 真实 resize：终端几何变化后摘要清空（不显示过期命中）。
        terminal.backend_mut().resize(80, 24);
        render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false).unwrap();
        let screen = frame_text(&terminal);
        assert!(
            !screen.contains("/usage"),
            "resize 后旧悬停不残留：{screen}"
        );

        // 6) 会话切换：重新悬停后 session_reset，摘要清空。
        let mouse = mouse_on(&terminal, "5 ");
        dispatch_composer_mouse(&mut model, mouse, &mut textarea, &state);
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        assert!(frame_text(&terminal).contains("/usage"));
        model.apply(&PresentationEvent::new(
            0xffff_ffff,
            kind::SESSION_RESET,
            serde_json::json!({ "sessionId": "session-new" }),
        ));
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let screen = frame_text(&terminal);
        assert!(!screen.contains("/usage"), "切会话后旧悬停不残留：{screen}");
    }

    #[test]
    fn hover_summary_is_a_suffix_and_yields_when_no_room_is_left() {
        // Wide: the current-owner keys remain the stable prefix and the
        // lower-priority hover summary fills only the remaining columns.
        let mut model = model_with_turns(4);
        model
            .status_snapshot
            .as_mut()
            .expect("snapshot")
            .values
            .insert("permission".into(), serde_json::json!("自动审查"));
        let mut textarea = TextArea::new();
        let mut state = TextAreaState::default();
        let mut terminal = crate::terminal::Terminal::new(FrameBuf::new(120, 30)).unwrap();
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let mouse = mouse_on(&terminal, "4 ");
        dispatch_composer_mouse(&mut model, mouse, &mut textarea, &state);
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let screen = frame_text(&terminal);
        assert!(
            screen.contains("/usage"),
            "floating hover tooltip visible: {screen:?}"
        );

        // Narrow window: floating hover tooltip still renders cleanly within bounds.
        let mut narrow = model_with_turns(4);
        narrow.fullscreen_mut().toggle_focus();
        let mut narrow_terminal = crate::terminal::Terminal::new(FrameBuf::new(60, 24)).unwrap();
        render(&mut narrow_terminal, &mut narrow, &mut textarea, &mut state);
        let mouse = mouse_on(&narrow_terminal, "4 ");
        dispatch_composer_mouse(&mut narrow, mouse, &mut textarea, &state);
        render(&mut narrow_terminal, &mut narrow, &mut textarea, &mut state);
        let narrow_screen = frame_text(&narrow_terminal);
        assert!(
            narrow_screen.contains("/usage"),
            "narrow floating tooltip stays visible: {narrow_screen:?}"
        );
    }

    #[test]
    fn narrow_status_model_hover_keeps_the_ellipsis_visible() {
        let mut model = model_with_turns(4);
        model.status_items.insert("model".into(), true);
        model.status_snapshot.as_mut().unwrap().values.extend(
            serde_json::json!({
                "model": "fixture-hover",
                "provider": "fixturehover",
                "reasoningEffort": "low",
            })
            .as_object()
            .unwrap()
            .clone(),
        );
        let mut textarea = TextArea::new();
        let mut state = TextAreaState::default();
        let mut terminal = crate::terminal::Terminal::new(FrameBuf::new(60, 24)).unwrap();
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let mouse = mouse_on(&terminal, "fixture-hover");
        dispatch_composer_mouse(&mut model, mouse, &mut textarea, &state);
        render(&mut terminal, &mut model, &mut textarea, &mut state);

        let screen = frame_text(&terminal);
        assert!(screen.contains("fixture-hover"), "{screen:?}");
        assert!(screen.contains("/model"), "{screen:?}");
    }

    #[test]
    fn composer_border_names_the_real_owner_without_colour() {
        let mut model = model_with_turns(1);
        model
            .status_snapshot
            .as_mut()
            .expect("snapshot")
            .values
            .insert("permission".into(), serde_json::json!("自动审查"));
        let mut textarea = TextArea::new();
        let mut state = TextAreaState::default();
        let mut terminal = crate::terminal::Terminal::new(FrameBuf::new(80, 24)).unwrap();

        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let border = composer_border(&terminal);
        // 阶段 1：永久移除无意义的 `输入` 焦点标签，保留权限与 ctx 状态。
        assert!(
            !condensed(&border).contains("输入"),
            "focus label removed in Stage 1: {border:?}"
        );
        assert!(
            condensed(&border).contains("自动审查") && border.contains("ctx 28%"),
            "permission and ctx stay visible: {border:?}"
        );
    }

    #[test]
    fn minimal_action_hint_names_clear_cancel_and_shell_stop_only_when_running() {
        let mut model = model_with_turns(1);
        model.screen_mode = ScreenMode::Minimal;
        let snapshot = model.status_snapshot.as_mut().expect("snapshot");
        snapshot
            .values
            .insert("permission".into(), serde_json::json!("自动审查"));
        snapshot
            .values
            .insert("model".into(), serde_json::json!("deepseek-chat"));
        let mut textarea = TextArea::new();
        let mut state = TextAreaState::default();
        let mut terminal = crate::terminal::Terminal::new(FrameBuf::new(80, 24)).unwrap();

        // Idle: no constant action hint.
        textarea.set_text("draft");
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let idle = composer_border(&terminal);
        println!("[minimal idle]\n{}", frame_text(&terminal));
        assert!(
            !idle.contains("Ctrl+C"),
            "idle must not advertise: {idle:?}"
        );
        assert!(condensed(&idle).contains("自动审查") && idle.contains("deepseek-chat"));

        // Running turn, non-empty draft: bottom row stays quiet with permission + model + ctx.
        model.status = AgentStatus::Running;
        let mut busy_terminal = crate::terminal::Terminal::new(FrameBuf::new(80, 24)).unwrap();
        render(&mut busy_terminal, &mut model, &mut textarea, &mut state);
        let clear = composer_border(&busy_terminal);
        assert!(condensed(&clear).contains("自动审查") && clear.contains("deepseek-chat"));

        // The 60x20 acceptance size keeps permission + model honest.
        let mut small_terminal = crate::terminal::Terminal::new(FrameBuf::new(60, 20)).unwrap();
        render(&mut small_terminal, &mut model, &mut textarea, &mut state);
        let small = composer_border(&small_terminal);
        assert!(condensed(&small).contains("自动审查"));
        assert!(
            small.contains("deepseek-chat"),
            "60x20 still shows the usable model: {small:?}"
        );

        // A blocking card owns its own cancel semantics; no turn gesture.
        let mut card = model_with_turns(1);
        card.screen_mode = ScreenMode::Minimal;
        card.status = AgentStatus::Running;
        card.apply(&PresentationEvent::new(
            2,
            kind::APPROVAL_REQUEST,
            serde_json::json!({"requestId":"ap-test","revision":1, "callId": "call-action", "toolName": "bash" }),
        ).with_control(true));
        textarea.set_text("draft");
        let mut action_card_terminal =
            crate::terminal::Terminal::new(FrameBuf::new(80, 24)).unwrap();
        render(
            &mut action_card_terminal,
            &mut card,
            &mut textarea,
            &mut state,
        );
        let card_border = composer_border(&action_card_terminal);
        assert!(
            !card_border.contains("Ctrl+C"),
            "card owns cancel: {card_border:?}"
        );

        // Foreground shell: stop while keeping the draft; never advertise Esc.
        let mut shell = model_with_turns(1);
        shell.screen_mode = ScreenMode::Minimal;
        shell.apply(&PresentationEvent::new(
            2,
            "dsh-build/shell",
            serde_json::json!({
                "version": 1,
                "executionId": "exec-cue",
                "submissionId": "sub-cue",
                "command": "sleep 8",
                "cwd": "/tmp",
                "state": "running",
                "seq": 2
            }),
        ));
        textarea.set_text("draft");
        let mut shell_terminal = crate::terminal::Terminal::new(FrameBuf::new(80, 24)).unwrap();
        render(&mut shell_terminal, &mut shell, &mut textarea, &mut state);
        let stop = composer_border(&shell_terminal);
        assert!(stop.contains("ctx 28%"), "ctx stays visible: {stop:?}");
        assert!(
            !condensed(&stop).contains("Esc退出"),
            "Esc is not the shell stop key: {stop:?}"
        );
    }

    #[test]
    fn the_bottom_bar_carries_only_transient_notices_now_that_todo_is_a_sheet() {
        let mut model = TimelineModel::new();
        model.apply(&PresentationEvent::new(
            1,
            kind::TODO_WRITE,
            serde_json::json!({
                "todos": [{ "content": "任务".repeat(80), "status": "in_progress" }]
            }),
        ));
        model.open_todo_panel();
        let mut textarea = TextArea::new();
        let mut state = TextAreaState::default();
        let mut terminal = crate::terminal::Terminal::new(FrameBuf::new(80, 24)).unwrap();
        render(&mut terminal, &mut model, &mut textarea, &mut state);

        assert!(
            model.bottom_bar_lines(80, true).is_empty(),
            "the Todo sheet owns its own rows and footer"
        );
        assert!(model.todo_sheet_open(), "/todo opens the shared sheet");

        // The sheet is an overlay: the global quit chord must not exit from
        // under it (the rule every other ModalSheet follows).
        let shared = SharedState::new();
        handle_key(
            &KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(
            !model.quit_confirm_armed(),
            "an open sheet blocks direct quit"
        );
        assert!(
            shared.sink.lock().unwrap().is_empty(),
            "no quit action from under the sheet"
        );
        // Esc closes the sheet; the quit arm then works again.
        handle_key(
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(!model.todo_sheet_open(), "Esc closes the Todo sheet");
        handle_key(
            &KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL),
            &shared,
            &mut textarea,
            &mut model,
        );
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let notice = model.bottom_bar_lines(80, true);
        assert_eq!(notice.len(), 1, "notice owns the bar again");
        assert!(
            notice[0].to_string().contains("再按一次 Ctrl+Q 退出"),
            "confirmation remains visible: {:?}",
            notice[0].to_string()
        );
    }

    #[test]
    fn parked_card_restores_caret_and_only_escape_cancels() {
        let mut model = minimal_busy_with_approval("自动审查", "deepseek-chat");
        let mut textarea = TextArea::new();
        textarea.set_text("draft");
        let mut state = TextAreaState::default();
        let shared = SharedState::new();
        handle_key(
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(model.blocking_parked());
        assert!(!model.card_keyboard(), "Esc parked the card");
        let mut parked_terminal = crate::terminal::Terminal::new(FrameBuf::new(80, 24)).unwrap();
        render(&mut parked_terminal, &mut model, &mut textarea, &mut state);
        let parked = composer_border(&parked_terminal);
        assert!(
            condensed(&parked).contains("自动审查"),
            "parked card keeps permission badge visible: {parked:?}"
        );
        assert!(
            parked_terminal.backend().cursor.is_some(),
            "parked card restores the composer caret"
        );

        handle_key(
            &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(textarea.text().is_empty());
        assert!(
            shared.sink.lock().unwrap().drain().is_empty(),
            "first Ctrl+C only clears the draft"
        );
        handle_key(
            &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(shared.sink.lock().unwrap().drain().is_empty());
        handle_key(
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(
            shared
                .sink
                .lock()
                .unwrap()
                .drain()
                .iter()
                .any(|action| action.r#type == "cancel")
        );

        // Empty parked draft from the start: Escape cancels.
        let mut empty_start = minimal_busy_with_approval("自动审查", "deepseek-chat");
        let mut empty_textarea = TextArea::new();
        let empty_shared = SharedState::new();
        handle_key(
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &empty_shared,
            &mut empty_textarea,
            &mut empty_start,
        );
        handle_key(
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &empty_shared,
            &mut empty_textarea,
            &mut empty_start,
        );
        let empty_actions = empty_shared.sink.lock().unwrap().drain();
        assert!(
            empty_actions.iter().any(|action| action.r#type == "cancel"),
            "empty parked Escape cancels: {empty_actions:?}"
        );

        // Active card owns Ctrl+C: no turn action cue and no composer caret.
        let mut active = minimal_busy_with_approval("自动审查", "deepseek-chat");
        let mut active_textarea = TextArea::new();
        active_textarea.set_text("draft");
        let mut active_terminal = crate::terminal::Terminal::new(FrameBuf::new(80, 24)).unwrap();
        render(
            &mut active_terminal,
            &mut active,
            &mut active_textarea,
            &mut state,
        );
        let active_border = composer_border(&active_terminal);
        println!(
            "[minimal active card] cursor={:?}\n{}",
            active_terminal.backend().cursor,
            frame_text(&active_terminal)
        );
        assert!(
            !active_border.contains("Ctrl+C"),
            "active card suppresses the turn hint: {active_border:?}"
        );
        assert!(
            active_terminal.backend().cursor.is_none(),
            "active card owns the keyboard, not the composer"
        );
    }

    #[test]
    fn minimal_permission_badge_stays_whole_at_exact_budget() {
        for width in [12u16, 13, 14, 20] {
            let mut model = minimal_busy_model("自动审查", "deepseek-chat");
            let mut textarea = TextArea::new();
            textarea.set_text("draft");
            let mut state = TextAreaState::default();
            let mut terminal = crate::terminal::Terminal::new(FrameBuf::new(width, 24)).unwrap();
            render(&mut terminal, &mut model, &mut textarea, &mut state);
            let border = composer_border(&terminal);
            println!("[minimal exact {width}]\n{}", frame_text(&terminal));
            let visible = condensed(&border);
            assert!(
                visible.contains("自动审查"),
                "{width} columns keeps the full permission badge: {border:?}"
            );
            assert!(
                !visible.contains("Ctrl"),
                "{width} columns drops the lower-priority action whole: {border:?}"
            );
            assert!(
                !visible.contains("……"),
                "{width} columns has no double elision: {border:?}"
            );
        }

        // 40 columns fits the complete action; permission still stays whole.
        let mut wide = minimal_busy_model("自动审查", "deepseek-chat");
        let mut textarea = TextArea::new();
        textarea.set_text("draft");
        let mut state = TextAreaState::default();
        let mut wide_terminal = crate::terminal::Terminal::new(FrameBuf::new(40, 24)).unwrap();
        render(&mut wide_terminal, &mut wide, &mut textarea, &mut state);
        let wide_border = composer_border(&wide_terminal);
        let wide_visible = condensed(&wide_border);
        assert!(wide_visible.contains("自动审查"));
        assert!(
            wide_border.contains("deepseek-chat"),
            "40 columns keeps permission + model: {wide_border:?}"
        );

        // EN long permission at its exact-budget edge: the badge wins.
        let mut english = minimal_busy_model("workspace-write", "deepseek-chat");
        let mut textarea = TextArea::new();
        textarea.set_text("draft");
        let mut state = TextAreaState::default();
        let mut english_terminal = crate::terminal::Terminal::new(FrameBuf::new(20, 24)).unwrap();
        render(
            &mut english_terminal,
            &mut english,
            &mut textarea,
            &mut state,
        );
        let english_border = composer_border(&english_terminal);
        println!("[minimal en 20]\n{}", frame_text(&english_terminal));
        let english_visible = condensed(&english_border);
        assert!(
            english_visible.contains("workspace-write"),
            "long permission stays whole: {english_border:?}"
        );
        assert!(
            !english_visible.contains("Ctrl"),
            "action is dropped before permission: {english_border:?}"
        );
        assert!(
            !english_visible.contains("……"),
            "no double elision in EN: {english_border:?}"
        );

        // Fullscreen threshold with the same long badge: the label is dropped
        // at 24 columns (inner width 20) but appears exactly at 26 (inner 22).
        let mut fullscreen = model_with_turns(1);
        fullscreen
            .status_snapshot
            .as_mut()
            .expect("snapshot")
            .values
            .insert("permission".into(), serde_json::json!("workspace-write"));
        let mut narrow_terminal = crate::terminal::Terminal::new(FrameBuf::new(24, 24)).unwrap();
        render(
            &mut narrow_terminal,
            &mut fullscreen,
            &mut textarea,
            &mut state,
        );
        let narrow_border = composer_border(&narrow_terminal);
        assert!(condensed(&narrow_border).contains("workspace-write"));
        assert!(
            !condensed(&narrow_border).contains("输入"),
            "24-column Fullscreen keeps the long permission and drops the label: {narrow_border:?}"
        );
        let mut threshold_terminal = crate::terminal::Terminal::new(FrameBuf::new(26, 24)).unwrap();
        render(
            &mut threshold_terminal,
            &mut fullscreen,
            &mut textarea,
            &mut state,
        );
        let threshold_border = composer_border(&threshold_terminal);
        assert!(condensed(&threshold_border).contains("workspace-write"));
        assert!(
            !condensed(&threshold_border).contains("输入"),
            "26-column Fullscreen never shows the retired focus label: {threshold_border:?}"
        );
    }

    #[test]
    fn active_card_hides_composer_caret_and_parked_or_normal_focus_restores_it() {
        let palette = crate::theme::palette();
        let (inactive_border, active_border) =
            (palette.prompt_border, palette.prompt_border_active);
        let mut model = model_with_turns(1);
        model
            .status_snapshot
            .as_mut()
            .expect("snapshot")
            .values
            .insert("permission".into(), serde_json::json!("自动审查"));
        model.status = AgentStatus::Running;
        model.apply(&PresentationEvent::new(
            2,
            kind::APPROVAL_REQUEST,
            serde_json::json!({"requestId":"ap-test","revision":1, "callId": "call-caret", "toolName": "bash" }),
        ).with_control(true));
        let mut textarea = TextArea::new();
        textarea.set_text("draft");
        let mut state = TextAreaState::default();
        let shared = SharedState::new();
        let mut active_terminal = crate::terminal::Terminal::new(FrameBuf::new(80, 24)).unwrap();
        render(&mut active_terminal, &mut model, &mut textarea, &mut state);
        println!(
            "[caret active] cursor={:?}\n{}",
            active_terminal.backend().cursor,
            frame_text(&active_terminal)
        );
        assert!(model.card_keyboard());
        assert!(active_terminal.backend().cursor.is_none());
        let y = composer_top_y(&active_terminal).expect("composer top border");
        assert_eq!(
            active_terminal.backend().buf[(0, y)].fg,
            inactive_border,
            "active-card border uses the inactive chrome role"
        );

        handle_key(
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(model.blocking_parked());
        assert!(!model.card_keyboard());
        let mut parked_terminal = crate::terminal::Terminal::new(FrameBuf::new(80, 24)).unwrap();
        render(&mut parked_terminal, &mut model, &mut textarea, &mut state);
        println!(
            "[caret parked] cursor={:?}\n{}",
            parked_terminal.backend().cursor,
            frame_text(&parked_terminal)
        );
        assert!(
            parked_terminal.backend().cursor.is_some(),
            "parked card returns focus/caret to the composer"
        );
        let y = composer_top_y(&parked_terminal).expect("composer top border");
        assert_eq!(
            parked_terminal.backend().buf[(0, y)].fg,
            active_border,
            "parked-card composer border becomes active"
        );

        // Normal Composer focus and Timeline focus keep their existing caret.
        let mut normal = model_with_turns(1);
        let mut normal_terminal = crate::terminal::Terminal::new(FrameBuf::new(80, 24)).unwrap();
        render(&mut normal_terminal, &mut normal, &mut textarea, &mut state);
        assert!(normal_terminal.backend().cursor.is_some());
        normal.fullscreen_mut().toggle_focus();
        let mut timeline_terminal = crate::terminal::Terminal::new(FrameBuf::new(80, 24)).unwrap();
        render(
            &mut timeline_terminal,
            &mut normal,
            &mut textarea,
            &mut state,
        );
        assert!(
            timeline_terminal.backend().cursor.is_none(),
            "Timeline focus keeps the caret hidden"
        );
    }
}

#[cfg(test)]
mod composer_mouse_focus_tests {
    //! 输入框鼠标焦点边界：只有文本区内的显式左键按下才把键盘所有权交回
    //! Composer；移动/悬停、滚轮、跨边界拖选续程与松开只喂引擎，不能从
    //! Timeline 等焦点面抢回焦点。用真实分发函数驱动（非仅路由表）。

    use super::*;
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

    fn publish_composer_rect(model: &mut TimelineModel, textarea: &TextArea) -> Rect {
        let mut state = TextAreaState::default();
        let area = Rect::new(0, 0, 60, 6);
        let mut terminal =
            crate::terminal::Terminal::new(ratatui::backend::TestBackend::new(60, 6))
                .expect("test backend");
        terminal
            .draw(|frame| {
                render_composer_block(frame, model, textarea, &mut state, area, true);
            })
            .unwrap();
        model
            .composer_ta_rect()
            .expect("render publishes the composer rect")
    }

    fn dispatch(
        model: &mut TimelineModel,
        textarea: &mut TextArea,
        kind: MouseEventKind,
        column: u16,
        row: u16,
    ) {
        dispatch_composer_mouse(
            model,
            MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            },
            textarea,
            &TextAreaState::default(),
        );
    }

    #[test]
    fn timeline_focus_survives_hover_wheel_drag_and_release_over_composer() {
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        textarea.set_text("draft");
        let rect = publish_composer_rect(&mut model, &textarea);
        model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
        let cursor = textarea.cursor();

        for kind in [
            MouseEventKind::Moved,
            MouseEventKind::ScrollUp,
            MouseEventKind::ScrollDown,
            MouseEventKind::Drag(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
            MouseEventKind::Down(MouseButton::Right),
        ] {
            dispatch(&mut model, &mut textarea, kind, rect.x + 2, rect.y);
            assert_eq!(
                model.fullscreen_focus(),
                FullscreenFocus::Timeline,
                "{kind:?} must not take keyboard focus"
            );
            assert_eq!(textarea.text(), "draft", "{kind:?} must not edit the draft");
            assert_eq!(
                textarea.cursor(),
                cursor,
                "{kind:?} must not move the cursor"
            );
            assert_eq!(
                textarea.selection_range(),
                None,
                "{kind:?} must not start a selection"
            );
        }
    }

    #[test]
    fn explicit_left_press_in_composer_takes_focus_and_places_cursor() {
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        textarea.set_text("hello");
        let rect = publish_composer_rect(&mut model, &textarea);
        model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);

        dispatch(
            &mut model,
            &mut textarea,
            MouseEventKind::Down(MouseButton::Left),
            rect.x + 3,
            rect.y,
        );

        assert_eq!(
            model.fullscreen_focus(),
            FullscreenFocus::Composer,
            "显式左键按下才把键盘所有权交回输入框"
        );
        assert_eq!(textarea.cursor(), 3, "点击位置落到光标");
        assert_eq!(textarea.text(), "hello", "点击不改草稿");
    }

    #[test]
    fn composer_drag_across_edge_keeps_engine_state_and_release_allows_next_click() {
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        textarea.set_text("abcdefghij");
        let rect = publish_composer_rect(&mut model, &textarea);

        dispatch(
            &mut model,
            &mut textarea,
            MouseEventKind::Down(MouseButton::Left),
            rect.x + 1,
            rect.y,
        );
        assert_eq!(
            model.fullscreen_focus(),
            FullscreenFocus::Composer,
            "输入框内起手先翻焦"
        );

        // 划出输入框：事件仍须到达引擎（路由 ComposerEngineThenTimeline），
        // 选中范围随拖选扩展；松开也在区外，引擎的 drag state 必须收尾。
        let outside_col = rect.x + rect.width + 2;
        dispatch(
            &mut model,
            &mut textarea,
            MouseEventKind::Drag(MouseButton::Left),
            outside_col,
            rect.y,
        );
        assert!(
            textarea.selection_range().is_some(),
            "跨边界拖动仍由引擎续程"
        );
        dispatch(
            &mut model,
            &mut textarea,
            MouseEventKind::Up(MouseButton::Left),
            outside_col,
            rect.y,
        );
        assert_eq!(
            model.fullscreen_focus(),
            FullscreenFocus::Composer,
            "区外松开不改变焦点"
        );

        // 松开后的下一次点击必须重新落点，而不是被改判为拖选续程。
        dispatch(
            &mut model,
            &mut textarea,
            MouseEventKind::Down(MouseButton::Left),
            rect.x + 3,
            rect.y,
        );
        assert_eq!(textarea.cursor(), 3, "下一次点击正常落点");
        assert_eq!(textarea.selection_range(), None, "新点击清掉上一轮选区");
    }
}

#[cfg(test)]
pub(super) mod transcript_mouse_recovery_tests {
    //! 用户回归：关闭只读子代理 transcript 后，当前会话的真实鼠标分发
    //! 必须恢复；切换会话再切回也不得残留 transcript 或“全鼠标吞掉”状态。
    //! Todo/Tasks 是 dock（非不透明浮层），可见时只吞自己 dock 内的命中，
    //! 时间线/composer 的鼠标照常路由。transcript 才是唯一的全屏不透明模态。

    use super::*;
    use crossterm::event::{MouseButton, MouseEventKind};
    use ratatui::backend::{Backend, TestBackend};
    use serde_json::json;

    /// `render_frame` needs `Backend + io::Write`; `TestBackend` lacks Write.
    pub(in crate::tui) struct WritableBackend {
        pub(in crate::tui) inner: TestBackend,
    }

    impl Backend for WritableBackend {
        type Error = std::io::Error;

        fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
        {
            self.inner.draw(content).map_err(|never| match never {})
        }
        fn hide_cursor(&mut self) -> std::io::Result<()> {
            self.inner.hide_cursor().map_err(|never| match never {})
        }
        fn show_cursor(&mut self) -> std::io::Result<()> {
            self.inner.show_cursor().map_err(|never| match never {})
        }
        fn get_cursor_position(&mut self) -> std::io::Result<ratatui::layout::Position> {
            self.inner
                .get_cursor_position()
                .map_err(|never| match never {})
        }
        fn set_cursor_position<P: Into<ratatui::layout::Position>>(
            &mut self,
            position: P,
        ) -> std::io::Result<()> {
            self.inner
                .set_cursor_position(position)
                .map_err(|never| match never {})
        }
        fn clear(&mut self) -> std::io::Result<()> {
            self.inner.clear().map_err(|never| match never {})
        }
        fn clear_region(&mut self, area: ClearType) -> std::io::Result<()> {
            self.inner
                .clear_region(area)
                .map_err(|never| match never {})
        }
        fn size(&self) -> std::io::Result<ratatui::layout::Size> {
            self.inner.size().map_err(|never| match never {})
        }
        fn window_size(&mut self) -> std::io::Result<ratatui::backend::WindowSize> {
            self.inner.window_size().map_err(|never| match never {})
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Backend::flush(&mut self.inner).map_err(|never| match never {})
        }

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_up(
            &mut self,
            region: std::ops::Range<u16>,
            n: u16,
        ) -> std::io::Result<()> {
            self.inner
                .scroll_region_up(region, n)
                .map_err(|never| match never {})
        }

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_down(
            &mut self,
            region: std::ops::Range<u16>,
            n: u16,
        ) -> std::io::Result<()> {
            self.inner
                .scroll_region_down(region, n)
                .map_err(|never| match never {})
        }
    }

    impl std::io::Write for WritableBackend {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn control(event_kind: &str, payload: serde_json::Value) -> PresentationEvent {
        PresentationEvent::new(u32::MAX, event_kind, payload).with_control(true)
    }

    fn enter(model: &mut TimelineModel, session_id: &str, generation: u64) {
        model.apply(&control(
            kind::CHAT_START,
            json!({ "sessionId": session_id, "generation": generation }),
        ));
        model.apply(&control(
            kind::WORK_SURFACE_SNAPSHOT,
            json!({
                "sessionId": session_id, "generation": generation,
                "revision": 1, "initial": true, "jobs": [],
                "subagents": [{ "kind": "child", "id": "child",
                                "activity": "running", "mode": "continuable" }]
            }),
        ));
    }

    fn parent_turn(model: &mut TimelineModel) {
        model.apply(&PresentationEvent::new(
            1,
            kind::USER_MESSAGE,
            json!({ "content": "parent question", "id": "u1" }),
        ));
        model.apply(&PresentationEvent::new(
            2,
            kind::ASSISTANT_MESSAGE,
            json!({ "content": "parent answer", "id": "a1" }),
        ));
    }

    fn open_transcript(model: &mut TimelineModel) {
        model.apply(&control(
            kind::SUBAGENT_TRANSCRIPT,
            json!({
                "parentSessionId": "session-a", "childSessionId": "child",
                "generation": 1, "revision": 2, "mode": "continuable",
                "activity": "running",
                "events": [{
                    "seq": 1, "kind": "assistant_message",
                    "payload": { "content": "child line", "id": "c1" }
                }]
            }),
        ));
        assert!(model.transcript_open());
    }

    fn render(model: &mut TimelineModel, textarea: &mut TextArea) -> Rect {
        let mut state = TextAreaState::default();
        let backend = WritableBackend {
            inner: TestBackend::new(100, 30),
        };
        let mut terminal = crate::terminal::Terminal::new(backend).expect("test backend");
        render_frame(&mut terminal, model, textarea, &mut state, true).expect("frame");
        model
            .presentation()
            .timeline_rect()
            .expect("fullscreen frame publishes the timeline rect")
    }

    /// Use the same Team-first routing order as the chat event loop.
    fn dispatch_mouse_like_runtime(
        model: &mut TimelineModel,
        textarea: &mut TextArea,
        mouse: MouseEvent,
    ) {
        let shared = SharedState::new();
        if crate::tui::team::TeamWorkspace::default().mouse(&mouse, model, &shared) {
            return;
        }
        crate::tui::runtime::dispatch_chat_mouse(
            model,
            mouse,
            textarea,
            &TextAreaState::default(),
            &shared,
        );
    }

    /// Click timeline rows until one carries a real node; returns whether the
    /// real routing handed the click to the Timeline (focus + selection).
    fn click_timeline_row(model: &mut TimelineModel, textarea: &mut TextArea) -> bool {
        let mut offset = 0;
        loop {
            model.fullscreen_mut().set_focus(FullscreenFocus::Composer);
            let mut reading = crate::tui::selection::ReadingRuntime::default();
            let mut term = crate::terminal::Terminal::new(WritableBackend {
                inner: TestBackend::new(100, 30),
            })
            .unwrap();
            let mut ws = crate::tui::selection::Workspace {
                root: model,
                editor: textarea,
                team: &mut Default::default(),
                shared: &SharedState::new(),
            };
            reading.begin(&mut ws);
            crate::render::frame::render_frame_reading(
                &mut term,
                ws.root,
                ws.editor,
                &mut TextAreaState::default(),
                true,
                Some(&mut reading),
            )
            .unwrap();
            let rect = ws.root.presentation().timeline_rect().unwrap();
            reading.publish(&mut ws);
            if offset >= rect.height {
                return false;
            }
            let row = rect.y + offset;
            offset += 1;
            let mut mouse = MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: rect.x.saturating_add(2),
                row,
                modifiers: KeyModifiers::NONE,
            };
            reading.event(&mut ws, &Event::Mouse(mouse));
            mouse.kind = MouseEventKind::Up(MouseButton::Left);
            reading.event(&mut ws, &Event::Mouse(mouse));
            if model.fullscreen_focus() == FullscreenFocus::Timeline
                && model.presentation().selected_id().is_some()
            {
                return true;
            }
        }
    }

    #[test]
    fn closing_transcript_restores_real_mouse_routing_in_the_same_session() {
        let mut model = TimelineModel::new();
        model.screen_mode = ScreenMode::Fullscreen;
        enter(&mut model, "session-a", 1);
        parent_turn(&mut model);
        let mut textarea = TextArea::new();
        let _ = render(&mut model, &mut textarea);
        open_transcript(&mut model);
        let _ = render(&mut model, &mut textarea);

        // Esc is the real key dispatch path; it closes the transcript and
        // returns to the single `/team` workbench by contract.
        handle_key(
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &SharedState::new(),
            &mut textarea,
            &mut model,
        );
        assert!(!model.transcript_open());
        assert!(
            model.modal_overlay_open() && !model.transcript_open(),
            "Esc returns to the Team workbench"
        );
        handle_key(
            &KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE),
            &SharedState::new(),
            &mut textarea,
            &mut model,
        );
        assert_eq!(textarea.text(), "", "the modal owns the keyboard");

        // A click outside dismisses Team and leaves the underlying focus alone.
        model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
        render(&mut model, &mut textarea);
        let ta_rect = model.composer_ta_rect().expect("composer rect published");
        dispatch_mouse_like_runtime(
            &mut model,
            &mut textarea,
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: ta_rect.x.saturating_add(2),
                row: ta_rect.y,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert!(
            !model.modal_overlay_open(),
            "clicking outside dismisses the Team workbench"
        );
        assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);

        render(&mut model, &mut textarea);
        dispatch_mouse_like_runtime(
            &mut model,
            &mut textarea,
            MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: ta_rect.x.saturating_add(2),
                row: ta_rect.y,
                modifiers: KeyModifiers::NONE,
            },
        );

        model.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
        assert!(model.modal_overlay_open());
        render(&mut model, &mut textarea);
        handle_key(
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &SharedState::new(),
            &mut textarea,
            &mut model,
        );
        assert!(!model.modal_overlay_open());
        render(&mut model, &mut textarea);
        let ta_rect = model.composer_ta_rect().expect("current editing row");
        dispatch_mouse_like_runtime(
            &mut model,
            &mut textarea,
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: ta_rect.x.saturating_add(2),
                row: ta_rect.y,
                modifiers: KeyModifiers::NONE,
            },
        );
        render(&mut model, &mut textarea);
        dispatch_mouse_like_runtime(
            &mut model,
            &mut textarea,
            MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: ta_rect.x.saturating_add(2),
                row: ta_rect.y,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert_eq!(model.fullscreen_focus(), FullscreenFocus::Composer);
        handle_key(
            &KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE),
            &SharedState::new(),
            &mut textarea,
            &mut model,
        );
        assert_eq!(textarea.text(), "k", "typing follows the mouse focus");
        textarea.set_text("");
        assert!(
            click_timeline_row(&mut model, &mut textarea),
            "clicking the main timeline restores focus and selection"
        );
        assert_eq!(model.presentation().selected_id(), Some(1));
    }

    #[test]
    fn transcript_and_mouse_state_do_not_leak_across_session_switches() {
        let mut model = TimelineModel::new();
        model.screen_mode = ScreenMode::Fullscreen;
        let mut textarea = TextArea::new();
        enter(&mut model, "session-a", 1);
        parent_turn(&mut model);
        let _ = render(&mut model, &mut textarea);
        open_transcript(&mut model);
        let _ = render(&mut model, &mut textarea);
        handle_key(
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &SharedState::new(),
            &mut textarea,
            &mut model,
        );
        assert!(
            model.modal_overlay_open(),
            "Esc returns to the Team workbench"
        );

        // Switch to a session that never opened a transcript.
        model.apply(&control(
            kind::SESSION_RESET,
            json!({ "sessionId": "session-b", "generation": 2 }),
        ));
        enter(&mut model, "session-b", 2);
        parent_turn(&mut model);
        assert!(!model.transcript_open());
        assert!(
            click_timeline_row(&mut model, &mut textarea),
            "the other session keeps live mouse routing"
        );

        // Switch back: no transcript residue, no mouse-ownership residue.
        model.apply(&control(
            kind::SESSION_RESET,
            json!({ "sessionId": "session-a", "generation": 3 }),
        ));
        enter(&mut model, "session-a", 3);
        parent_turn(&mut model);
        assert!(
            !model.transcript_open(),
            "transcript never crosses sessions"
        );
        assert!(
            click_timeline_row(&mut model, &mut textarea),
            "switching back restores the current session's mouse"
        );
    }
}

#[cfg(test)]
mod session_resume_drafts {
    use super::*;
    use crate::tui::paste::insert_image_chip_preflighted;
    use crossterm::event::{KeyEventKind, MouseButton, MouseEventKind};
    use serde_json::json;

    fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
        PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
    }

    fn reset(model: &mut TimelineModel, id: &str, generation: u32, tentative: bool) {
        model.apply(&control(
            kind::SESSION_RESET,
            json!({
                "sessionId": id, "generation": generation, "sessionSwitch": true,
                "instance": format!("writer-{id}"),
                "resumeRequestId": match &model.resume_wait {
                    ResumeWait::AwaitingAck { op_id, .. } if tentative => Some(op_id),
                    _ => None,
                }
            }),
        ));
    }

    fn picker(model: &mut TimelineModel, target: &str) {
        model.apply(&control(
            kind::RESUME_PICKER,
            json!({
                "sessions": [{"sessionId": target, "title": target}]
            }),
        ));
        assert!(model.resume_picker_open());
    }

    #[test]
    fn search_results_delivered_after_close_leave_the_picker_closed() {
        let mut model = TimelineModel::new();
        picker(&mut model, "needle");
        model.resume_picker.as_mut().unwrap().handle_paste("needle");
        model.close_resume_picker();
        for building in [true, false] {
            model.apply(&control(
                kind::RESUME_SEARCH_RESULTS,
                json!({"query":"needle", "building":building, "items":[{"sessionId":"needle"}]}),
            ));
            assert!(!model.resume_picker_open());
        }
    }

    #[test]
    fn escape_and_interrupt_clear_only_the_pending_resume_receipt() {
        for key in [
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        ] {
            let mut model = TimelineModel::new();
            reset(&mut model, "current", 1, false);
            model.apply(&control(
                kind::COMMANDS,
                json!({"commands": [{"name": "resume", "description": "Resume", "takesOverInput": true}]}),
            ));
            model.show_toast("Existing warning", HintOutcome::Warning);
            model.arm_pending_input_ownership_if_takes_over("/resume");
            assert!(model.resume_loading_visible());
            handle_key(&key, &SharedState::new(), &mut TextArea::new(), &mut model);
            assert!(model.resume_loading.is_none());
            assert_eq!(model.toast().unwrap().0.text, "Existing warning");
        }
    }

    #[test]
    fn resume_loading_ends_with_its_open_and_preserves_other_receipts() {
        let mut model = TimelineModel::new();
        reset(&mut model, "current", 1, false);
        model.apply(&control(
            kind::COMMANDS,
            json!({"commands": [
                {"name": "resume", "description": "Resume", "takesOverInput": true},
                {"name": "sessions", "description": "Resume", "takesOverInput": true}
            ]}),
        ));
        model.show_toast("Earlier failure", HintOutcome::Error);
        model.arm_pending_input_ownership_if_takes_over("/resume");
        assert_eq!(model.toast().unwrap().0.text, tr(k::RESUME_LOADING));
        model.arm_pending_input_ownership_if_takes_over("/resume");
        picker(&mut model, "target");
        assert_eq!(model.toast().unwrap().0.text, "Earlier failure");
        model.close_resume_picker();
        model.arm_pending_input_ownership_if_takes_over("/sessions");
        model.show_toast("New warning", HintOutcome::Warning);
        model.apply(&control(
            kind::COMMAND_RESULT,
            json!({"text": "unable to open", "outcome":"error"}),
        ));
        assert!(model.resume_loading.is_none());
        assert_eq!(model.toast().unwrap().0.text, "Earlier failure");
        model.arm_pending_input_ownership_if_takes_over("/resume");
        reset(&mut model, "other", 2, false);
        assert!(model.resume_loading.is_none());
    }

    #[test]
    fn model_commands_keep_editor_anchors_and_send_only_image_labels() {
        for command in ["/model flash high", "/effort high", "/model [Image #1]"] {
            let mut model = TimelineModel::new();
            let mut editor = TextArea::new();
            reset(&mut model, "source", 1, false);
            model.consume_switch_draft_restore(&mut editor);
            editor.insert_str(&format!("{command} "));
            insert_image_chip_preflighted(&mut editor, &mut model, "image/png", b"private bytes");
            let text = editor.text().to_owned();
            let cursor = editor.cursor();
            let anchor = editor.elements()[0].range.clone();
            let mut action = super::input::composer_submit_action(&mut editor, &mut model).unwrap();
            model.attach_model_drafts(&mut action);
            assert_eq!(action.r#type, "command-submit");
            assert_eq!(action.line.as_deref(), Some(command));
            assert_eq!(action.values.unwrap()["imageDrafts"], json!(["[Image #1]"]));
            assert!(action.images.is_none());
            assert_eq!(editor.text(), text);
            assert_eq!(editor.cursor(), cursor);
            assert_eq!(editor.elements()[0].range, anchor);
            assert_eq!(model.image_chips().len(), 1);
        }
    }

    #[test]
    fn model_apply_includes_only_its_own_stashed_or_pending_drafts() {
        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        reset(&mut model, "source", 1, false);
        model.consume_switch_draft_restore(&mut editor);
        editor.insert_str("private draft");
        insert_image_chip_preflighted(&mut editor, &mut model, "image/png", b"private bytes");
        model.stash_draft(&editor);
        model.apply(&control(
            kind::MODEL_DETAIL,
            json!({"capability":"supported"}),
        ));
        let pending = super::input::composer_submit_action(&mut editor, &mut model).unwrap();
        assert!(editor.text().is_empty());
        let apply = || TuiAction::model_apply("p", "text", None, 2);
        let mut action = apply();
        model.attach_model_drafts(&mut action);
        let labels = action.values.unwrap()["imageDrafts"].clone();
        assert_eq!(labels.as_array().unwrap().len(), 2);
        assert!(
            labels
                .to_string()
                .contains(pending.submission_id.as_deref().unwrap())
        );
        assert!(!labels.to_string().contains("private"));
        let mut child = apply();
        child.side_window = Some(crate::dto::SideWindow {
            parent: "source".into(),
            generation: 1,
            child: Some("other".into()),
            opening: None,
        });
        model.attach_model_drafts(&mut child);
        assert!(child.values.is_none());
        reset(&mut model, "other", 2, false);
        model.consume_switch_draft_restore(&mut editor);
        let mut other = apply();
        model.attach_model_drafts(&mut other);
        assert!(other.values.is_none());
    }

    #[test]
    fn key_and_mouse_capture_exact_chip_draft_and_restore_across_outcomes() {
        for mouse in [false, true] {
            let shared = SharedState::new();
            let mut model = TimelineModel::new();
            let mut textarea = TextArea::new();
            reset(&mut model, "source", 1, false);
            model.consume_switch_draft_restore(&mut textarea);

            let text = "literal [Image #1]\ncaption ";
            textarea.set_text(text);
            textarea.set_cursor(text.len());
            insert_image_chip_preflighted(&mut textarea, &mut model, "image/png", &[0x89, 0x50]);
            let original_text = textarea.text().to_string();
            let chip = model.image_chips()[0].data_b64.clone();
            assert_eq!(textarea.elements()[0].range.start, text.len());

            picker(&mut model, "target");
            handle_key(
                &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
                &shared,
                &mut textarea,
                &mut model,
            );
            assert_eq!(
                shared.sink.lock().unwrap().drain()[0].r#type,
                "resume-close"
            );
            assert_eq!(textarea.text(), original_text);

            let confirm = |model: &mut TimelineModel, textarea: &mut TextArea| {
                picker(model, "target");
                if mouse {
                    let mut terminal = crate::terminal::Terminal::new(
                        super::transcript_mouse_recovery_tests::WritableBackend {
                            inner: ratatui::backend::TestBackend::new(80, 24),
                        },
                    )
                    .unwrap();
                    terminal
                        .draw(|frame| {
                            let area = frame.area();
                            render_resume_picker_overlay(frame, model, area);
                        })
                        .unwrap();
                    let hit = model.resume_picker_hit().unwrap();
                    let selected = hit
                        .rows
                        .iter()
                        .position(|row| *row == ResumeHitRow::Row(0))
                        .unwrap();
                    let click = MouseEvent {
                        kind: MouseEventKind::Down(MouseButton::Left),
                        column: hit.inner.x + 1,
                        row: hit.inner.y + selected as u16,
                        modifiers: KeyModifiers::NONE,
                    };
                    for _ in 0..2 {
                        let actions = handle_resume_picker_mouse(&click, model);
                        emit_resume_actions(actions, model, textarea, &shared);
                    }
                } else {
                    for kind in [KeyEventKind::Press, KeyEventKind::Release] {
                        handle_key(
                            &KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, kind),
                            &shared,
                            textarea,
                            model,
                        );
                    }
                }
                let actions = shared.sink.lock().unwrap().drain();
                assert_eq!(actions.len(), 1);
                assert_eq!(actions[0].r#type, "resume-apply");
                assert_eq!(actions[0].session_id.as_deref(), Some("target"));
                actions[0].request_id.clone().unwrap()
            };

            let refused = confirm(&mut model, &mut textarea);
            model.apply(&control(kind::RESUME_COMPLETE, json!({})));
            assert!(model.resume_wait.active());
            model.apply(&control(kind::RESUME_COMPLETE, json!({
                "requestId": refused, "sourceInstance": "writer-source", "sourceGeneration": 1, "rejected": true
            })));
            assert!(!model.resume_wait.active());
            assert_eq!(textarea.text(), original_text);
            assert_eq!(model.image_chips()[0].data_b64, chip);

            confirm(&mut model, &mut textarea);
            reset(&mut model, "target", 2, true);
            assert!(model.consume_switch_draft_restore(&mut textarea));
            assert!(
                textarea.text().is_empty(),
                "the tentative target never shows the source draft"
            );
            reset(&mut model, "source", 3, false);
            model.apply(&control(kind::RESUME_COMPLETE, json!({})));
            assert!(model.consume_switch_draft_restore(&mut textarea));
            assert_eq!(textarea.text(), original_text);
            assert_eq!(textarea.elements()[0].range.start, text.len());
            assert_eq!(model.image_chips()[0].data_b64, chip);
            assert!(shared.sink.lock().unwrap().drain().is_empty());

            let opened = confirm(&mut model, &mut textarea);
            reset(&mut model, "target", 4, true);
            assert!(model.resume_wait.installing());
            for (request, generation, instance) in [
                (&refused, 4, "writer-target"),
                (&opened, 2, "writer-target"),
                (&opened, 4, "writer-old"),
            ] {
                model.apply(&control(kind::RESUME_COMPLETE,
                    json!({"requestId":request,"instance":instance,"sessionId":"target","generation":generation})));
                assert!(model.resume_wait.installing());
            }
            model.apply(&control(
                kind::RESUME_COMPLETE,
                json!({"requestId":opened,"instance":"writer-target","sessionId":"target","generation":4}),
            ));
            assert!(!model.resume_wait.active());
            assert!(model.consume_switch_draft_restore(&mut textarea));
            assert!(textarea.text().is_empty());
            assert!(model.image_chips().is_empty());
            reset(&mut model, "source", 5, false);
            model.consume_switch_draft_restore(&mut textarea);
            assert_eq!(textarea.text(), original_text);
            assert_eq!(model.image_chips()[0].data_b64, chip);
        }
    }

    #[test]
    fn resume_wait_retires_only_the_addressed_operation_and_restores_before_the_first_key() {
        let shared = SharedState::new();
        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        reset(&mut model, "target", 0, false);
        model.consume_switch_draft_restore(&mut editor);
        editor.insert_str("target draft");
        model.capture_session_draft(&editor);
        reset(&mut model, "source", 1, false);
        model.consume_switch_draft_restore(&mut editor);
        editor.set_text("original");
        let start = |model: &mut TimelineModel, editor: &TextArea| {
            emit_resume_actions(
                vec![TuiAction::resume_apply(Some("target".into()))],
                model,
                editor,
                &shared,
            );
            shared
                .sink
                .lock()
                .unwrap()
                .drain()
                .pop()
                .unwrap()
                .request_id
                .unwrap()
        };
        let first = start(&mut model, &editor);
        let refuse = |op: &str, owner: &str, generation: u32| {
            control(
                kind::RESUME_COMPLETE,
                json!({"requestId":op,"rejected":true,"sourceInstance":owner,"sourceGeneration":generation}),
            )
        };
        model.apply(&refuse(&first, "writer-source", 1));
        let next = start(&mut model, &editor);
        assert_ne!(first, next);
        for event in [
            refuse(&first, "writer-source", 1),
            refuse(&next, "writer-retired", 1),
            refuse(&next, "writer-source", 0),
            control(kind::RESUME_COMPLETE, json!({})),
        ] {
            model.apply(&event);
            assert!(model.resume_wait.active());
        }
        let ResumeWait::AwaitingAck { since, .. } = &mut model.resume_wait else {
            panic!()
        };
        *since -= Duration::from_secs(6);
        assert!(model.resume_wait.overdue());
        assert_eq!(editor.text(), "original");
        reset(&mut model, "target", 2, true);
        let key = KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE);
        handle_key(&key, &shared, &mut editor, &mut model);
        assert!(editor.text().is_empty());
        let ack = control(
            kind::RESUME_COMPLETE,
            json!({
                "requestId":next,"sessionId":"target","generation":2,"instance":"writer-target"
            }),
        );
        model.apply(&ack);
        handle_key(&key, &shared, &mut editor, &mut model);
        model.apply(&ack);
        assert_eq!(editor.text(), "target draft!");
        start(&mut model, &editor);
        reset(&mut model, "source", 3, false);
        assert!(!model.resume_wait.active());
        model.consume_switch_draft_restore(&mut editor);
        assert_eq!(editor.text(), "original");
        start(&mut model, &editor);
        let mut team = team::TeamWorkspace::default();
        for generation in [1, 3] {
            model.release_window(
                &control(
                    kind::SESSION_RELEASED,
                    json!({
                        "sessionId":"source","generation":generation,"instance":"writer-source"
                    }),
                ),
                &mut editor,
                &mut team,
            );
            assert_eq!(model.resume_wait.active(), generation != 3);
        }
        assert!(model.released_notice().is_some());
    }

    #[test]
    fn effective_drafts_survive_many_switches_and_ctrl_s_consumes_the_stash() {
        let shared = SharedState::new();
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        for n in 0..22 {
            reset(&mut model, &format!("session-{n}"), n, false);
            model.consume_switch_draft_restore(&mut textarea);
            if n < 11 {
                textarea.set_text(&format!("draft-{n}\nsecond line"));
            }
            model.capture_session_draft_for_switch(&textarea);
        }
        for n in 0..11 {
            reset(&mut model, &format!("session-{n}"), 23 + n, false);
            model.consume_switch_draft_restore(&mut textarea);
            assert_eq!(textarea.text(), format!("draft-{n}\nsecond line"));
        }
        handle_key(
            &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(textarea.text().is_empty());
        assert!(model.has_draft_stash());
        handle_key(
            &KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert_eq!(textarea.text(), "draft-10\nsecond line");
        assert!(!model.has_draft_stash());
        textarea.set_text("");
        model.capture_session_draft_for_switch(&textarea);
        reset(&mut model, "elsewhere", 35, false);
        reset(&mut model, "session-10", 36, false);
        model.consume_switch_draft_restore(&mut textarea);
        assert!(
            textarea.text().is_empty(),
            "the consumed draft must not resurrect"
        );
    }
}

#[cfg(test)]
mod plan_goal_fixtures {
    use super::rendered_text as frame;
    use super::*;
    use serde_json::{Value, json};

    fn apply(model: &mut TimelineModel, event_kind: &str, payload: Value) {
        let mut event = PresentationEvent::new(u32::MAX, event_kind, payload).with_control(true);
        if matches!(event_kind, kind::QUESTION | kind::PLAN_REVIEW_SETTLED) {
            event.session_id = model.session_id.clone();
            if let Some(instance) = &model.instance {
                event.payload["instance"] = json!(instance);
            }
        }
        model.apply(&event);
    }

    fn review(model: &mut TimelineModel, request_id: &str) {
        apply(
            model,
            kind::QUESTION,
            json!({
                "revision":1,"phase":"blocking","callId":"exit-tool-42","requestId": request_id,
                "questions": [{
                    "id": "plan-review", "question": "May I proceed?",
                    "detail": "# Fixture Plan\n\nCheck **bold facts**.\n\n1. Read the plan.\n\n```rust\nlet result = true;\n```",
                    "options": [{ "label": "Back to planning" }, { "label": "Ship this" }],
                    "intent": { "kind": "plan-review", "approve": "Ship this", "callId": "exit-tool-42" }
                }]
            }),
        );
    }

    fn key(model: &mut TimelineModel, editor: &mut TextArea, shared: &SharedState, code: KeyCode) {
        use crossterm::event::KeyEventKind::{Press, Release};
        for kind in [Press, Release] {
            handle_key(
                &KeyEvent::new_with_kind(code, KeyModifiers::NONE, kind),
                shared,
                editor,
                model,
            );
        }
    }

    #[test]
    fn short_review_reserves_only_painted_rows() {
        let mut model = TimelineModel::new();
        apply(
            &mut model,
            kind::QUESTION,
            json!({"revision":1,"phase":"blocking","requestId":"r","questions":[{"id":"p","question":"Ready?", "detail":"short", "options":[{"label":"OK"}],"intent":{"kind":"plan-review","approve":"OK"}}]}),
        );
        let height = model.blocking_row_count(100, true);
        assert_eq!(height, 4);
        assert_eq!(
            model.bounded_blocking_lines(100, height, true).len(),
            height
        );
    }

    #[test]
    fn long_review_shares_the_scroll_window_with_the_budget() {
        let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
        for mode in [ScreenMode::Minimal, ScreenMode::Fullscreen] {
            let mut model = TimelineModel::new();
            model.screen_mode = mode;
            let detail = "中文 row\n\n".repeat(20) + "last";
            apply(
                &mut model,
                kind::QUESTION,
                json!({
                    "revision":1,"phase":"blocking","requestId":"r",
                    "questions":[{"id":"p","question":"Ready?", "detail":detail,
                        "options":[{"label":"OK"}],"intent":{"kind":"plan-review","approve":"OK"}}]
                }),
            );
            for (width, limit) in [(100, 12), (24, 8), (80, 12)] {
                assert_eq!(model.blocking_row_count(width, true), 12);
                let rows = model.bounded_blocking_lines(width, limit, true);
                assert_eq!(rows.len(), limit);
                model.handle_plan_review_key(&KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
                let rows = model.bounded_blocking_lines(width, limit, true);
                assert!(rows[0].to_string().contains("/41"));
                assert!(
                    rows[0].to_string().ends_with("0 rows left")
                        || rows[0].to_string().ends_with("↓0")
                );
                assert!(rows.iter().any(|line| line.to_string().contains("last")));
            }
        }
    }

    #[test]
    fn full_and_minimal_review_markdown_and_never_approve_from_reading() {
        crate::i18n::set_locale(crate::i18n::Locale::En);
        for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
            for (width, height) in [(80, 24), (24, 11)] {
                let shared = SharedState::new();
                let mut model = TimelineModel::new();
                model.screen_mode = mode;
                apply(
                    &mut model,
                    kind::CHAT_START,
                    json!({"sessionId": "source", "instance":"source-entry", "generation": 4}),
                );
                let mut editor = TextArea::new();
                editor.set_text("original draft");
                review(&mut model, "plan-1");
                let screen = frame(&mut model, &mut editor, width, height);
                assert!(
                    screen.contains("Fixture Plan"),
                    "{mode:?} {width}x{height}\n{screen}"
                );
                assert!(!screen.contains("# Fixture Plan"), "{screen}");
                assert!(screen.contains("▎ Read plan"), "{screen}");
                if width == 80 {
                    assert!(screen.contains("Check bold facts."), "{screen}");
                    assert!(screen.contains("let result = true;"), "{screen}");
                }
                key(&mut model, &mut editor, &shared, KeyCode::Enter);
                assert!(model.presentation().viewer().is_some());
                key(&mut model, &mut editor, &shared, KeyCode::Esc);
                assert!(model.presentation().viewer().is_none());
                assert!(shared.sink.lock().unwrap().drain().is_empty());
                key(&mut model, &mut editor, &shared, KeyCode::Tab);
                let screen = frame(&mut model, &mut editor, width, height);
                assert!(screen.contains("▎ 1 Approve"), "{screen}");
                key(&mut model, &mut editor, &shared, KeyCode::Enter);
                let actions = shared.sink.lock().unwrap().drain();
                assert_eq!(actions.len(), 1);
                assert_eq!(actions[0].r#type, "plan-review-decision");
                assert_eq!(actions[0].value.as_deref(), Some("approve"));
                assert_eq!(actions[0].approval_key.as_deref(), Some("exit-tool-42"));
                assert_eq!(actions[0].request_id.as_deref(), Some("plan-1"));
                assert_eq!(actions[0].generation, Some(4));
                assert_eq!(editor.text(), "original draft");
            }
        }
    }

    #[test]
    fn review_escape_completion_and_attached_draft_have_distinct_owners() {
        for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
            let shared = SharedState::new();
            let mut model = TimelineModel::new();
            model.screen_mode = mode;
            apply(
                &mut model,
                kind::CHAT_START,
                json!({"sessionId": "source", "instance":"source-entry", "generation": 1}),
            );
            apply(
                &mut model,
                kind::COMMANDS,
                json!({"commands": [{"name": "goal"}]}),
            );
            let mut editor = TextArea::new();
            editor.set_text("/go ");
            model.insert_reference(
                &mut editor,
                4..4,
                "fixture.txt".into(),
                "/tmp/fixture.txt".into(),
                true,
            );
            review(&mut model, "layered-review");
            for code in [KeyCode::Right, KeyCode::Tab, KeyCode::Enter, KeyCode::Enter] {
                key(&mut model, &mut editor, &shared, code);
            }
            assert!(
                shared.sink.lock().unwrap().drain().is_empty(),
                "empty feedback cannot submit"
            );
            handle_paste("please revise", &mut editor, &mut model);
            key(&mut model, &mut editor, &shared, KeyCode::Esc);
            assert!(model.card_keyboard(), "first Esc leaves feedback input");
            key(&mut model, &mut editor, &shared, KeyCode::Esc);
            assert!(model.blocking_parked(), "second Esc parks the review");
            editor.set_cursor(3);
            model.update_command_menu_at_cursor(editor.text(), editor.cursor());
            assert!(model.menu_open());
            key(&mut model, &mut editor, &shared, KeyCode::Tab);
            assert_eq!(&editor.text()[..5], "/goal");
            assert!(model.blocking_parked());
            assert!(!model.menu_open());
            key(&mut model, &mut editor, &shared, KeyCode::Tab);
            assert!(model.card_keyboard());
            key(&mut model, &mut editor, &shared, KeyCode::Esc);
            assert!(model.blocking_parked());
            let draft = editor.text().to_owned();
            handle_key(
                &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
                &shared,
                &mut editor,
                &mut model,
            );
            assert!(editor.text().is_empty());
            assert!(model.reference_chips.is_empty());
            assert!(
                shared.sink.lock().unwrap().drain().is_empty(),
                "clear never interrupts"
            );
            handle_key(
                &KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
                &shared,
                &mut editor,
                &mut model,
            );
            assert_eq!(editor.text(), draft);
            assert_eq!(model.reference_chips.len(), 1);
            key(&mut model, &mut editor, &shared, KeyCode::Esc);
            assert_eq!(shared.sink.lock().unwrap().drain()[0].r#type, "cancel");
            assert_eq!(editor.text(), draft);
        }
    }

    #[test]
    fn feedback_and_original_draft_survive_esc_and_switch_back_to_same_request() {
        let shared = SharedState::new();
        let mut model = TimelineModel::new();
        model.screen_mode = ScreenMode::Minimal;
        apply(
            &mut model,
            kind::CHAT_START,
            json!({"sessionId": "source", "instance":"source-entry", "generation": 1}),
        );
        let mut editor = TextArea::new();
        editor.set_text("original prompt draft");
        review(&mut model, "request-live");

        for code in [KeyCode::Tab, KeyCode::Tab, KeyCode::Enter] {
            key(&mut model, &mut editor, &shared, code);
        }
        handle_paste("feedback line one\r\nsecond line", &mut editor, &mut model);
        key(&mut model, &mut editor, &shared, KeyCode::Esc);
        assert!(
            model.card_keyboard(),
            "Esc inside feedback returns to review"
        );
        assert!(shared.sink.lock().unwrap().drain().is_empty());
        key(&mut model, &mut editor, &shared, KeyCode::Esc);
        assert!(!model.card_keyboard(), "a second Esc returns to composer");
        model.capture_session_draft_for_switch(&editor);
        apply(
            &mut model,
            kind::SESSION_RESET,
            json!({"sessionId": "other", "instance":"other-entry", "generation": 2, "sessionSwitch": true}),
        );
        model.consume_switch_draft_restore(&mut editor);
        assert!(editor.text().is_empty());
        assert!(!model.has_pending_questions());
        editor.set_text("other session draft");
        model.capture_session_draft_for_switch(&editor);
        apply(
            &mut model,
            kind::SESSION_RESET,
            json!({"sessionId": "source", "instance":"source-entry", "generation": 3, "sessionSwitch": true}),
        );
        model.consume_switch_draft_restore(&mut editor);
        review(&mut model, "request-live");
        // Controls drain ahead of the replayed historic turn boundary.
        model.apply(&PresentationEvent::new(
            1,
            kind::USER_MESSAGE,
            json!({"content": "previous turn entered"}),
        ));
        model.apply(&PresentationEvent::new(
            2,
            kind::TURN,
            json!({"turn": 1, "reason": {"kind": "completed"}}),
        ));
        assert!(
            !model.peek_commits(80).is_empty(),
            "old history remains printable"
        );
        apply(
            &mut model,
            kind::PLAN_REVIEW_SETTLED,
            json!({"requestId": "previous-review","callId":"exit-tool-42","revision":1,"outcome":"feedback"}),
        );
        assert!(
            model.blocking_parked() && model.has_plan_review(),
            "unrelated receipt cannot change the parked review"
        );

        for code in [
            KeyCode::Tab,
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::Tab,
            KeyCode::Tab,
            KeyCode::Enter,
        ] {
            key(&mut model, &mut editor, &shared, code);
        }
        let screen = frame(&mut model, &mut editor, 80, 24);
        assert!(screen.contains("feedback line one"), "{screen}");
        assert!(screen.contains("second line"), "{screen}");
        assert!(
            shared.sink.lock().unwrap().drain().is_empty(),
            "review restores with reading focus"
        );
        key(&mut model, &mut editor, &shared, KeyCode::Enter);
        assert!(
            shared.sink.lock().unwrap().drain().is_empty(),
            "preview first"
        );
        key(&mut model, &mut editor, &shared, KeyCode::Enter);
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].value.as_deref(), Some("continue"));
        assert_eq!(
            actions[0].text.as_deref(),
            Some("feedback line one\nsecond line")
        );
        assert_eq!(actions[0].generation, Some(3));
        assert_eq!(editor.text(), "original prompt draft");
        apply(
            &mut model,
            kind::PLAN_REVIEW_SETTLED,
            json!({"requestId": "request-live","callId":"exit-tool-42","revision":1,"outcome":"feedback"}),
        );
        assert!(!model.has_pending_questions());

        review(&mut model, "request-close");
        key(&mut model, &mut editor, &shared, KeyCode::BackTab);
        key(&mut model, &mut editor, &shared, KeyCode::Enter);
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].value.as_deref(), Some("close"));
        assert_eq!(editor.text(), "original prompt draft");
    }

    #[test]
    fn goal_reopen_and_blocked_detail_follow_projection_in_both_layouts() {
        for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
            let shared = SharedState::new();
            let mut model = TimelineModel::new();
            model.screen_mode = mode;
            apply(
                &mut model,
                kind::CHAT_START,
                json!({"sessionId": "reopened", "generation": 1}),
            );
            model.apply(&PresentationEvent::new(1, kind::TURN, json!({"turn": 4})));
            apply(
                &mut model,
                kind::STATUS_SNAPSHOT,
                json!({
                    "revision": 1, "values": { "locale": "en", "plan": {"active": false, "pending": true},
                        "goal": {"objective": "Finish fixture work", "roundsStarted": 2, "maxGoalRounds": 8,
                                 "phase": "active", "activation": "disarmed"} }
                }),
            );
            let mut editor = TextArea::new();
            editor.set_text("untouched");
            let screen = frame(&mut model, &mut editor, 84, 25);
            assert!(screen.contains("Plan (pending on)"), "{screen}");
            assert!(screen.contains("Goal 2/8 · Needs resume"), "{screen}");
            let open = KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL);
            handle_key(&open, &shared, &mut editor, &mut model);
            let detail = frame(&mut model, &mut editor, 84, 25);
            assert!(detail.contains("Finish fixture work"), "{detail}");
            key(&mut model, &mut editor, &shared, KeyCode::End);
            let detail = frame(&mut model, &mut editor, 84, 25);
            assert!(detail.contains("Use /goal resume to continue"), "{detail}");
            assert!(!detail.contains("Automatic continuation armed"), "{detail}");
            key(&mut model, &mut editor, &shared, KeyCode::Esc);
            assert_eq!(editor.text(), "untouched");
            apply(
                &mut model,
                kind::STATUS_SNAPSHOT,
                json!({
                    "revision": 2, "values": { "locale": "en", "plan": {"active": true, "pending": false},
                        "goal": {"objective": "Finish fixture work", "roundsStarted": 3, "maxGoalRounds": 8,
                                 "phase": "blocked", "activation": "disarmed", "blockedReason": "Fixture blocked on review"} }
                }),
            );
            let screen = frame(&mut model, &mut editor, 84, 25);
            assert!(screen.contains("Plan (pending off)"), "{screen}");
            assert!(screen.contains("Goal 3/8 · Blocked"), "{screen}");
            handle_key(&open, &shared, &mut editor, &mut model);
            let mut detail = frame(&mut model, &mut editor, 84, 25);
            for _ in 0..4 {
                key(&mut model, &mut editor, &shared, KeyCode::PageDown);
                detail.push_str(&frame(&mut model, &mut editor, 84, 25));
            }
            assert!(detail.contains("Fixture blocked on review"), "{detail}");
            assert!(shared.sink.lock().unwrap().drain().is_empty());
        }
    }
}
#[test]
fn toast_expires_or_dismisses_without_consuming_a_key() {
    let mut model = TimelineModel::new();
    model.show_toast("Saved", HintOutcome::Success);
    let shown = model.toast().unwrap().1;
    model.expire_toast(shown + std::time::Duration::from_secs(2));
    assert!(model.toast().is_some());
    model.expire_toast(shown + std::time::Duration::from_secs(3));
    assert!(model.toast().is_none());
    assert!(model.dirty);
    model.show_toast("Copied", HintOutcome::Success);
    let mut editor = TextArea::new();
    handle_key(
        &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &SharedState::new(),
        &mut editor,
        &mut model,
    );
    assert!(model.toast().is_none());
    assert_eq!(editor.text(), "x");

    model.show_toast("Save failed", HintOutcome::Error);
    model.record_toast_clipping(false);
    let shown = model.toast().unwrap().1;
    model.expire_toast(shown + std::time::Duration::from_secs(10));
    let shared = SharedState::new();
    handle_key(
        &KeyEvent::new(KeyCode::F(12), KeyModifiers::NONE),
        &shared,
        &mut editor,
        &mut model,
    );
    assert!(model.toast().is_some());
    handle_key(
        &KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
        &shared,
        &mut editor,
        &mut model,
    );
    assert!(model.toast().is_none());
    assert_eq!(editor.text(), "xy");
}

mod live_input_contract {
    mod pages;

    use super::*;
    use crossterm::event::{MouseButton, MouseEventKind};
    use serde_json::json;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn model_menu(model: &mut TimelineModel) {
        model.apply(
            &PresentationEvent::new(
                u32::MAX,
                kind::MODEL_PICKER,
                json!({
                    "stage": "flat", "revision": 1,
                    "models": [
                        {"provider":"vendor","id":"first","name":"First model"},
                        {"provider":"vendor","id":"second","name":"Second model"}
                    ]
                }),
            )
            .with_control(true),
        );
    }

    fn point(kind: MouseEventKind, at: Rect) -> MouseEvent {
        MouseEvent {
            kind,
            column: at.x,
            row: at.y,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn click(model: &mut TimelineModel, at: Rect, shared: &SharedState, editor: &mut TextArea) {
        assert!(!at.is_empty());
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            dispatch_chat_mouse(
                model,
                point(kind, at),
                editor,
                &TextAreaState::default(),
                shared,
            );
        }
    }

    #[test]
    fn redraw_grants_keyboard_and_paste_to_the_visible_layer() {
        use super::super::ui_runtime::UiSurface;

        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        let shared = SharedState::new();
        handle_live_key(&press(KeyCode::Char('x')), &shared, &mut editor, &mut model);
        assert!(
            editor.text().is_empty(),
            "input without a declared owner must be ignored"
        );

        model_menu(&mut model);
        let normal = rendered_text(&mut model, &mut editor, 100, 30);
        assert!(normal.contains("First model"));
        let first = model.model_picker().unwrap().cursor.cursor();
        model.show_toast("Fixture error", HintOutcome::Error);
        handle_live_key(&press(KeyCode::Insert), &shared, &mut editor, &mut model);
        assert_eq!(model.model_picker().unwrap().cursor.cursor(), first);
        assert!(rendered_text(&mut model, &mut editor, 100, 30).contains("Fixture error"));
        let repeat =
            KeyEvent::new_with_kind(KeyCode::Down, KeyModifiers::NONE, KeyEventKind::Repeat);
        handle_live_key(&repeat, &shared, &mut editor, &mut model);
        assert_ne!(model.model_picker().unwrap().cursor.cursor(), first);
        assert!(!rendered_text(&mut model, &mut editor, 100, 30).contains("Fixture error"));

        let key = press(KeyCode::Char('?'));
        handle_live_key(&key, &shared, &mut editor, &mut model);
        rendered_text(&mut model, &mut editor, 100, 30);
        assert!(model.scoped_help_open());
        let (surface, text) = model.sheet.runtime.paste("first".into()).unwrap();
        paste::handle_routed_paste(surface, &text, &mut editor, &mut model);
        assert!(model.model_picker().unwrap().filter.is_empty());
        assert!(editor.text().is_empty());
        let back = model.sheet.more;
        click(&mut model, back, &shared, &mut editor);
        assert!(!model.scoped_help_open());

        rendered_text(&mut model, &mut editor, 20, 5);
        assert!(model.sheet.runtime.paste("ignored".into()).is_none());
        handle_live_key(&press(KeyCode::Enter), &shared, &mut editor, &mut model);
        assert!(model.is_model_picker_open());
        assert!(shared.sink.lock().unwrap().is_empty());
        rendered_text(&mut model, &mut editor, 100, 30);
        let (surface, text) = model.sheet.runtime.paste("first".into()).unwrap();
        assert!(matches!(
            surface,
            UiSurface::Sheet(super::super::modal_sheet::ModalLayer::Model)
        ));
        model.show_toast("Old error", HintOutcome::Error);
        model.record_toast_clipping(false);
        paste::handle_routed_paste(surface, &text, &mut editor, &mut model);
        assert!(model.toast().is_none());
        assert_eq!(model.model_picker().unwrap().filter.text(), "first");
        assert!(editor.text().is_empty());
    }

    #[test]
    fn model_query_keeps_jk_and_escape_returns_through_details() {
        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        let shared = SharedState::new();

        model_menu(&mut model);
        rendered_text(&mut model, &mut editor, 100, 30);
        for ch in ['j', 'k'] {
            handle_live_key(&press(KeyCode::Char(ch)), &shared, &mut editor, &mut model);
        }
        assert_eq!(model.model_picker().unwrap().filter.text(), "jk");

        // Restore matching rows, then open the current row's details.
        for _ in 0..2 {
            handle_live_key(&press(KeyCode::Backspace), &shared, &mut editor, &mut model);
        }
        handle_live_key(&press(KeyCode::Char('f')), &shared, &mut editor, &mut model);
        let details = KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL);
        handle_live_key(&details, &shared, &mut editor, &mut model);
        rendered_text(&mut model, &mut editor, 100, 30);
        assert!(model.model_picker().unwrap().details.is_some());

        handle_live_key(&press(KeyCode::Esc), &shared, &mut editor, &mut model);
        let picker = model.model_picker().unwrap();
        assert!(picker.details.is_none());
        assert_eq!(picker.filter.text(), "f");
        rendered_text(&mut model, &mut editor, 100, 30);
        handle_live_key(&press(KeyCode::Esc), &shared, &mut editor, &mut model);
        assert!(model.model_picker().unwrap().filter.is_empty());
        handle_live_key(&press(KeyCode::Esc), &shared, &mut editor, &mut model);
        assert!(!model.is_model_picker_open());
        assert!(editor.text().is_empty());
        assert!(shared.sink.lock().unwrap().is_empty());
    }

    #[test]
    fn rewind_requires_a_second_press_even_when_enter_repeats() {
        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        let shared = SharedState::new();
        model.apply(
            &PresentationEvent::new(
                u32::MAX,
                kind::REWIND_PICKER,
                json!({"turns": [{"turn": 2, "boundary": 12, "label": "Earlier turn"}]}),
            )
            .with_control(true),
        );
        rendered_text(&mut model, &mut editor, 100, 30);

        let enter = press(KeyCode::Enter);
        let repeat =
            KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, KeyEventKind::Repeat);
        handle_live_key(&enter, &shared, &mut editor, &mut model);
        assert!(model.rewind_picker().unwrap().confirm.is_some());
        rendered_text(&mut model, &mut editor, 100, 30);
        for _ in 0..3 {
            handle_live_key(&repeat, &shared, &mut editor, &mut model);
        }
        assert!(model.rewind_picker().unwrap().confirm.is_some());
        assert!(shared.sink.lock().unwrap().is_empty());

        handle_live_key(&enter, &shared, &mut editor, &mut model);
        assert!(model.rewind_picker().is_none());
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "rewind-apply");
    }

    #[test]
    fn empty_enter_and_ignored_click_leave_the_error_visible() {
        let shared = SharedState::new();
        let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
        for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
            let mut model = TimelineModel::new();
            let mut editor = TextArea::new();
            model.screen_mode = mode;
            model.apply(
                &PresentationEvent::new(u32::MAX, kind::JUMP_PICKER, json!({})).with_control(true),
            );
            let initial = rendered_text(&mut model, &mut editor, 100, 30);
            let reason = match mode {
                ScreenMode::Fullscreen => "No two turns",
                ScreenMode::Minimal => "Turn jump is available",
            };
            assert!(initial.contains(reason), "{initial}");
            handle_live_key(&press(KeyCode::Enter), &shared, &mut editor, &mut model);
            assert!(model.toast().is_some());
            assert!(shared.sink.lock().unwrap().is_empty());
            handle_live_key(&press(KeyCode::Char('x')), &shared, &mut editor, &mut model);
            assert_eq!(editor.text(), "x");
            assert!(model.toast().is_none());
        }

        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        model.apply(
            &PresentationEvent::new(
                u32::MAX,
                kind::REWIND_PICKER,
                json!({
                    "turns": [{"boundary": 12, "label": "Earlier turn"}]
                }),
            )
            .with_control(true),
        );
        model.show_toast("Fixture error", HintOutcome::Error);
        rendered_text(&mut model, &mut editor, 100, 30);
        let panel = model.sheet.panel;
        assert!(!panel.contains(Position::ORIGIN));
        click(&mut model, Rect::new(0, 0, 1, 1), &shared, &mut editor);
        assert!(model.rewind_picker().is_some());
        assert!(rendered_text(&mut model, &mut editor, 100, 30).contains("Fixture error"));
        handle_live_key(&press(KeyCode::Esc), &shared, &mut editor, &mut model);
        assert!(model.rewind_picker().is_none());
        assert!(model.toast().is_none());
    }

    #[test]
    fn pointing_at_the_selected_reader_block_dismisses_feedback_but_chrome_does_not() {
        let shared = SharedState::new();
        for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
            let mut model = TimelineModel::new();
            let mut editor = TextArea::new();
            model.screen_mode = mode;
            model
                .presentation_mut()
                .open_text_viewer("Fixture Reader", "READER-BLOCK-ONE\n\nREADER-BLOCK-TWO");
            let frame = rendered_text(&mut model, &mut editor, 100, 30);
            let panel = model.presentation().viewer_modal_rect().unwrap();
            let line = frame
                .lines()
                .position(|line| line.contains("READER-BLOCK-TWO"))
                .unwrap() as u16;
            let block = Rect::new(panel.x + 3, line, 1, 1);
            click(&mut model, block, &shared, &mut editor);
            let selected = model.presentation().viewer().unwrap().selected().unwrap();

            model.show_toast("Fixture error", HintOutcome::Error);
            rendered_text(&mut model, &mut editor, 100, 30);
            let title = Rect::new(panel.x + 3, panel.y + 1, 1, 1);
            click(&mut model, title, &shared, &mut editor);
            assert!(rendered_text(&mut model, &mut editor, 100, 30).contains("Fixture error"));
            click(&mut model, block, &shared, &mut editor);
            assert!(!rendered_text(&mut model, &mut editor, 100, 30).contains("Fixture error"));
            assert_eq!(
                model.presentation().viewer().unwrap().selected(),
                Some(selected)
            );
        }
    }

    #[test]
    fn clearing_an_accepted_reader_search_dismisses_its_prior_copy_error() {
        let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
        let shared = SharedState::new();
        for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
            let mut model = TimelineModel::new();
            let mut editor = TextArea::new();
            model.screen_mode = mode;
            model
                .presentation_mut()
                .open_text_viewer("Fixture Reader", "SEARCH-MATCH one\n\nSEARCH-MATCH two");
            rendered_text(&mut model, &mut editor, 100, 30);
            handle_live_key(&press(KeyCode::Char('/')), &shared, &mut editor, &mut model);
            rendered_text(&mut model, &mut editor, 100, 30);
            model.show_toast("Prior paste error", HintOutcome::Error);
            model.record_toast_clipping(false);
            let (surface, query) = model.sheet.runtime.paste("SEARCH-MATCH".into()).unwrap();
            paste::handle_routed_paste(surface, &query, &mut editor, &mut model);
            assert!(model.toast().is_none());
            handle_live_key(&press(KeyCode::Enter), &shared, &mut editor, &mut model);
            let accepted = rendered_text(&mut model, &mut editor, 100, 30);
            assert!(
                accepted.contains("1/2 · block 1/2 · Search: SEARCH-MATCH"),
                "{accepted}"
            );

            model.show_toast("Fixture copy error", HintOutcome::Error);
            handle_live_key(&press(KeyCode::Insert), &shared, &mut editor, &mut model);
            assert!(rendered_text(&mut model, &mut editor, 100, 30).contains("Fixture copy error"));
            let repeat_esc =
                KeyEvent::new_with_kind(KeyCode::Esc, KeyModifiers::NONE, KeyEventKind::Repeat);
            handle_live_key(&repeat_esc, &shared, &mut editor, &mut model);
            let cleared = rendered_text(&mut model, &mut editor, 100, 30);
            assert!(cleared.contains("Fixture Reader"));
            assert!(!cleared.contains("Search: SEARCH-MATCH"));
            assert!(!cleared.contains("Fixture copy error"));
        }
    }

    #[test]
    fn copy_result_only_exposes_full_text_for_missing_or_current_reader_source() {
        let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
        for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
            let shared = SharedState::new();
            let mut model = TimelineModel::new();
            let mut editor = TextArea::new();
            model.screen_mode = mode;
            let old = model
                .presentation_mut()
                .open_text_viewer("Old Reader", "Old body");
            model.presentation_mut().close_viewer();
            let current = model
                .presentation_mut()
                .open_text_viewer("New Reader", "New body");

            for (source, can_read) in [
                (None, true),
                (Some(json!(current.to_string())), true),
                (Some(json!(old)), false),
                (Some(json!(null)), false),
                (Some(json!(true)), false),
                (Some(json!({"opening": old.to_string()})), false),
                (Some(json!([old.to_string()])), false),
                (Some(json!("obsolete")), false),
                (Some(json!(old.to_string())), false),
            ] {
                let reason = format!(
                    "Copy diagnostic head\n{}Copy diagnostic tail",
                    "Detail line\n".repeat(40)
                );
                let mut payload = json!({"ok": false, "reason": reason});
                if let Some(value) = &source {
                    payload["requestId"] = value.clone();
                }
                model.apply(
                    &PresentationEvent::new(u32::MAX, kind::COPY_RESULT, payload)
                        .with_control(true),
                );
                let toast = rendered_text(&mut model, &mut editor, 100, 30);
                assert!(
                    toast.contains("Copy failed: Copy diagnostic head"),
                    "{mode:?} {source:?}"
                );
                assert!(
                    !toast.contains("Copy diagnostic tail"),
                    "{mode:?} {source:?}"
                );

                let quickref = KeyEvent::new(KeyCode::Char('.'), KeyModifiers::CONTROL);
                handle_live_key(&quickref, &shared, &mut editor, &mut model);
                let help = rendered_text(&mut model, &mut editor, 100, 30);
                assert!(help.contains("Shortcut reference"), "{mode:?} {source:?}");
                assert_eq!(
                    help.contains("Read the full result"),
                    can_read,
                    "{mode:?} {source:?}"
                );
                handle_live_key(&press(KeyCode::Char('D')), &shared, &mut editor, &mut model);
                let opened = rendered_text(&mut model, &mut editor, 100, 30);
                if can_read {
                    assert!(
                        opened.contains("Full result") && opened.contains("Copy diagnostic head"),
                        "{mode:?} {source:?}"
                    );
                } else {
                    assert!(
                        opened.contains("Shortcut reference")
                            && !opened.contains("Copy diagnostic head"),
                        "{mode:?} {source:?}"
                    );
                }
                handle_live_key(&press(KeyCode::Esc), &shared, &mut editor, &mut model);
                assert!(
                    rendered_text(&mut model, &mut editor, 100, 30).contains("New Reader"),
                    "{mode:?} {source:?}"
                );
                assert!(shared.sink.lock().unwrap().is_empty());
            }
        }
    }

    #[test]
    fn idle_minimal_toast_borrows_only_a_bare_adjacent_separator() {
        use ratatui::backend::{Backend, TestBackend};
        use ratatui::{TerminalOptions, Viewport};
        let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));

        for (scene, width, height) in [
            ("idle", 100, 24),
            ("hint", 100, 24),
            ("menu", 100, 24),
            ("shell", 100, 24),
            ("activity", 100, 24),
            ("wrapped", 100, 24),
            ("narrow", 44, 7),
            ("resync", 44, 7),
            ("resync", 60, 24),
            ("resync", 100, 36),
            ("warning", 44, 7),
            ("resync-execute", 44, 7),
            ("resync-read-file", 44, 7),
        ] {
            let mut model = TimelineModel::new();
            model.screen_mode = ScreenMode::Minimal;
            let mut editor = TextArea::new();
            editor.set_text("Existing draft");
            match scene {
                "hint" => {
                    model.command_hint = Some(CommandHint::new("Input hint", HintOutcome::Neutral));
                }
                "menu" => {
                    model.apply(
                        &PresentationEvent::new(
                            u32::MAX,
                            kind::COMMANDS,
                            json!({"commands": [{"name": "model"}]}),
                        )
                        .with_control(true),
                    );
                    editor.set_text("/m");
                    model.update_command_menu("/m");
                    assert!(model.command_menu_rows() > 0);
                }
                "shell" => model.shell_mode = true,
                "activity" => {
                    model.status_items.insert("activity".into(), true);
                    model.status = AgentStatus::Running;
                    model.set_turn_started_at_for_test(Some(std::time::Instant::now()));
                }
                "resync" | "warning" => model.notice_resync(),
                "resync-execute" | "resync-read-file" => {
                    model.last_tool = Some(
                        if scene == "resync-execute" {
                            "execute"
                        } else {
                            "read_file"
                        }
                        .into(),
                    );
                    model.notice_resync();
                }
                _ => {}
            }

            let mut terminal = Terminal::with_options(
                transcript_mouse_recovery_tests::WritableBackend {
                    inner: TestBackend::new(width, height),
                },
                TerminalOptions {
                    viewport: Viewport::Inline(5),
                },
            )
            .unwrap();
            let mut state = TextAreaState::default();
            render_frame(&mut terminal, &mut model, &mut editor, &mut state, true).unwrap();
            let viewport = terminal.viewport_area();
            let cursor = terminal.backend_mut().get_cursor_position().unwrap();
            let composer = model.composer_block_rect().unwrap();
            let before = terminal.backend().inner.buffer().clone();
            if scene == "activity" {
                assert!(
                    Rect::new(composer.x, composer.y, composer.width, 1)
                        .positions()
                        .any(|pos| before[pos].symbol() != "─")
                );
            }
            if scene == "wrapped" {
                model.show_toast(
                    "Permission denied while reading project settings. Check the path.",
                    HintOutcome::Error,
                );
            } else if scene == "warning" {
                model.show_toast("Partially saved", HintOutcome::Warning);
            } else {
                model.show_toast("Saved", HintOutcome::Success);
            }
            render_frame(&mut terminal, &mut model, &mut editor, &mut state, true).unwrap();
            assert_eq!(terminal.viewport_area(), viewport, "{scene}");
            assert_eq!(model.composer_block_rect(), Some(composer), "{scene}");
            assert_eq!(
                terminal.backend_mut().get_cursor_position().unwrap(),
                cursor,
                "{scene}"
            );
            let after = terminal.backend().inner.buffer();
            if matches!(scene, "idle" | "narrow" | "resync" | "warning")
                || scene.starts_with("resync-")
            {
                let (status, _) = model.status_line();
                let status_row = composer.y - 1;
                let status_cells = ratcn::text_width::display_width_u16(&status);
                let painted = |buf: &ratatui::buffer::Buffer, row| {
                    (composer.x..composer.right())
                        .map(|x| buf[(x, row)].symbol())
                        .collect::<String>()
                };
                let line = painted(after, status_row);
                assert!(
                    painted(&before, status_row).starts_with(&status),
                    "{scene} {width}"
                );
                assert!(line.starts_with(&status), "{scene} {width}: {line}");
                for x in composer.x..composer.x + status_cells {
                    assert_eq!(after[(x, status_row)], before[(x, status_row)]);
                }
                let receipt = if scene == "warning" {
                    "Partially saved"
                } else {
                    "Saved"
                };
                if scene.starts_with("resync-") {
                    let above = painted(after, status_row - 1);
                    assert!(above.contains("✓ Saved"), "{scene} {width}: {above}");
                } else {
                    assert!(line.contains(receipt), "{scene} {width}: {line}");
                }
            }
            let edits_and_status = Rect::new(
                composer.x,
                composer.y + 1,
                composer.width,
                composer.height - 1,
            );
            for pos in edits_and_status.positions() {
                assert_eq!(
                    after[pos], before[pos],
                    "{scene}: input or status at {pos:?}"
                );
            }

            let divider = Rect::new(composer.x, composer.y, composer.width, 1);
            if scene == "idle" || (scene == "resync" && width == 100) {
                let card_x = composer.right() - 44;
                assert_eq!(after[(card_x, composer.y - 2)].symbol(), "▍");
                assert_eq!(after[(card_x, composer.y)].symbol(), "▍");
                assert_eq!(after[(composer.right() - 3, composer.y)].symbol(), "┘");
                for pos in divider
                    .positions()
                    .filter(|pos| pos.x < card_x || pos.x >= composer.right() - 2)
                {
                    assert_eq!(after[pos], before[pos], "outside card at {pos:?}");
                }
            } else {
                for pos in divider.positions() {
                    assert_eq!(after[pos], before[pos], "{scene}: separator at {pos:?}");
                }
            }
        }
    }

    #[test]
    fn long_toast_keeps_the_model_confirmation_target_visible() {
        let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
        for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
            for (width, height) in [(44, 7), (100, 30)] {
                let shared = SharedState::new();
                let mut model = TimelineModel::new();
                let mut editor = TextArea::new();
                model.screen_mode = mode;
                model_menu(&mut model);
                model.show_toast(&"Permission denied. ".repeat(20), HintOutcome::Error);
                let before = rendered_text(&mut model, &mut editor, width, height);
                assert!(before.contains("Permission denied."), "{before}");
                assert!(before.contains("▎ First model"), "{before}");
                handle_live_key(&press(KeyCode::Enter), &shared, &mut editor, &mut model);
                let actions = shared.sink.lock().unwrap().take_durable_since(0);
                assert_eq!(actions.len(), 1);
                assert_eq!(actions[0].r#type, "model-pick-model");
                assert_eq!(actions[0].model.as_deref(), Some("first"));
            }
        }
    }

    #[test]
    fn resume_without_optional_revisions_shows_notice_once_and_help_scrolls() {
        let shared = SharedState::new();
        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        let event = PresentationEvent::new(
            u32::MAX,
            kind::RESUME_PICKER,
            json!({
                "sessions": [{"sessionId":"fixture","title":"Fixture session"}],
                "notice": "Fixture host notice"
            }),
        )
        .with_control(true);
        model.apply(&event);
        let start = rendered_text(&mut model, &mut editor, 100, 30);
        assert!(start.contains("Fixture host notice"));
        let before = model.resume_picker().unwrap().selected_session_id();
        handle_live_key(&press(KeyCode::Char('?')), &shared, &mut editor, &mut model);
        assert!(model.toast().is_none());
        model.apply(&event);
        assert!(model.toast().is_none(), "duplicate host feedback returned");
        assert_eq!(model.resume_picker().unwrap().selected_session_id(), before);

        rendered_text(&mut model, &mut editor, 44, 7);
        assert!(model.sheet.help_last > 0, "there must be hidden help rows");
        let panel = model.sheet.panel;
        dispatch_chat_mouse(
            &mut model,
            point(
                MouseEventKind::ScrollDown,
                Rect::new(panel.x + 2, panel.y + 2, 1, 1),
            ),
            &mut editor,
            &TextAreaState::default(),
            &shared,
        );
        assert!(model.sheet.help_scroll > 0);
        let help = rendered_text(&mut model, &mut editor, 44, 7);
        assert_ne!(help, start);
        let footer = model.sheet.more;
        click(&mut model, footer, &shared, &mut editor);
        assert!(!model.scoped_help_open());
        assert_eq!(model.resume_picker().unwrap().selected_session_id(), before);
    }

    #[test]
    fn long_error_is_readable_in_a_narrow_workspace_and_sheet() {
        for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
            let mut model = TimelineModel::new();
            let mut editor = TextArea::new();
            model.screen_mode = mode;
            model.show_toast(
                &format!(
                    "Permission denied. {}",
                    "The directory is read only. ".repeat(16)
                ),
                HintOutcome::Error,
            );
            assert!(rendered_text(&mut model, &mut editor, 44, 7).contains("Permission denied"));
            model_menu(&mut model);
            assert!(rendered_text(&mut model, &mut editor, 44, 7).contains("Permission denied"));
        }
    }
}

#[cfg(test)]
mod unified_design_contract_tests {
    use super::*;
    use crossterm::event::{MouseButton, MouseEventKind};
    use ratatui::backend::TestBackend;
    use ratatui::style::Modifier;
    use serde_json::json;

    #[test]
    fn parked_approval_uses_tab_for_return_and_keeps_control_a_for_editing() {
        let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::Zh));
        for (width, height) in [(100, 32), (80, 24), (60, 20), (44, 12), (44, 7)] {
            let mut model = TimelineModel::new();
            model.apply(
                &PresentationEvent::new(
                    1,
                    "approval_request",
                    json!({"requestId":"ap-test","revision":1,
                        "callId":"approval", "toolName":"bash", "reason":"waiting"
                    }),
                )
                .with_control(true),
            );
            let mut input = TextArea::new();
            input.insert_str("draft");
            let shared = SharedState::new();
            let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
            let control_a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
            let mut terminal =
                Terminal::new(super::transcript_mouse_recovery_tests::WritableBackend {
                    inner: TestBackend::new(width, height),
                })
                .unwrap();
            let mut state = TextAreaState::default();
            render_fullscreen_frame(&mut terminal, &mut model, &mut input, &mut state, true)
                .unwrap();
            assert!(model.card_keyboard());
            handle_key(&esc, &shared, &mut input, &mut model);
            assert!(model.blocking_parked());
            render_fullscreen_frame(&mut terminal, &mut model, &mut input, &mut state, true)
                .unwrap();
            let buffer = terminal.backend().inner.buffer();
            let badge = buffer
                .area
                .positions()
                .find(|position| {
                    buffer[*position].symbol() == "["
                        && position.x + 1 < width
                        && buffer[(position.x + 1, position.y)].symbol() == "?"
                })
                .expect("parked approval capsule");
            assert!(matches!(
                model.sheet.runtime.mouse(MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: badge.x,
                    row: badge.y,
                    modifiers: KeyModifiers::NONE,
                }),
                Some(super::super::ui_runtime::UiIntent::RestoreParkedCard)
            ));
            handle_key(&control_a, &shared, &mut input, &mut model);
            assert!(model.blocking_parked());
            assert_eq!(input.cursor(), 0);
            handle_key(
                &KeyEvent::from(KeyCode::Tab),
                &shared,
                &mut input,
                &mut model,
            );
            assert!(model.card_keyboard());
            assert_eq!(input.text(), "draft");
            assert!(shared.sink.lock().unwrap().drain().is_empty());
        }
    }

    #[test]
    fn a_compact_toast_leaves_the_title_and_active_scope_visible() {
        let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::Zh));
        let mut model = TimelineModel::new();
        let fields: Vec<_> = (0..10).map(|index| json!({"id":format!("x{index}"),"label":format!("Field {index}"),"kind":"bool","value":true})).collect();
        model.apply(
            &PresentationEvent::new(u32::MAX, kind::SETTINGS_PICKER, json!({"fields":fields}))
                .with_control(true),
        );
        model.show_toast("保存失败", HintOutcome::Error);
        let text = rendered_text(&mut model, &mut TextArea::new(), 44, 7);
        let title = text
            .lines()
            .find(|line| line.replace(' ', "").contains("设置[默认]"))
            .expect("left-aligned compact title remains visible");
        let title = title.replace(' ', "");
        assert!(title.starts_with("╭设置[默认]"), "{title}");
        assert!(text.replace(' ', "").contains("保存失败"), "{text}");
    }

    #[test]
    fn mono_form_selection_approval_and_backdrop_keep_distinct_modifiers() {
        if crate::theme::color_support() != crate::theme::ColorSupport::Mono {
            return;
        }
        let mut model = TimelineModel::new();
        model.apply(&PresentationEvent::new(u32::MAX, kind::SETTINGS_PICKER, json!({
            "fields":[{"id":"presentEnabled","label":"Deliverables fixture","kind":"bool","value":true}]
        })).with_control(true));
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| {
                frame.buffer_mut()[(0, 0)].set_symbol("X");
                let area = frame.area();
                render_settings_picker_overlay(frame, &mut model, area);
                crate::theme::adapt_buffer(frame.buffer_mut(), area);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = model.sheet.layout.row_rects[0];
        assert!(buffer[(row.x, row.y)].modifier.contains(Modifier::REVERSED));
        assert!(!buffer[(0, 0)].modifier.contains(Modifier::DIM));
        model.close_settings_picker();
        model.apply(
            &PresentationEvent::new(
                1,
                "approval_request",
                json!({"requestId":"ap-test","revision":1,
                    "callId":"staged", "toolName":"bash", "reason":"waiting"
                }),
            )
            .with_control(true),
        );
        assert!(model.blocking_lines().iter().any(|line| {
            line.spans.iter().any(|span| {
                span.content.contains("[1]")
                    && span.style.add_modifier.contains(Modifier::UNDERLINED)
            })
        }));
    }
}

#[test]
fn a_double_click_cannot_decide_the_next_patch_approval() {
    use crossterm::event::{MouseButton::Left, MouseEventKind::*};
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    let shared = SharedState::new();
    let control =
        |kind: &str, data| PresentationEvent::new(u32::MAX, kind, data).with_control(true);
    model.apply(&control(
        "screen_mode",
        serde_json::json!({"mode":"fullscreen"}),
    ));
    for id in ["first", "second"] {
        model.apply(&control(
            "approval_request",
            serde_json::json!({
                "requestId":id,"revision":1,"toolName":"apply_patch","reason":"check changes"
            }),
        ));
    }
    rendered_text(&mut model, &mut editor, 44, 24);
    let target = model.approvals.front().unwrap().buttons[0].0;
    let click = |model: &mut TimelineModel, editor: &mut TextArea| {
        for kind in [Down(Left), Up(Left)] {
            runtime::dispatch_chat_mouse(
                model,
                MouseEvent {
                    kind,
                    row: target.y,
                    column: target.x,
                    modifiers: KeyModifiers::NONE,
                },
                editor,
                &TextAreaState::default(),
                &shared,
            );
        }
    };
    click(&mut model, &mut editor);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].request_id.as_deref(), Some("first"));
    model.apply(&control(
        "approval_decided",
        serde_json::json!({"requestId":"first","revision":1,"outcome":"allowed-once"}),
    ));
    rendered_text(&mut model, &mut editor, 44, 24);
    assert_eq!(target, model.approvals.front().unwrap().buttons[0].0);
    click(&mut model, &mut editor);
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    assert!(!model.approvals.front().unwrap().sent);
}

#[test]
fn question_release_requires_the_original_visible_option() {
    use crossterm::event::{MouseButton::Left, MouseEventKind::*};
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    let shared = SharedState::new();
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            "screen_mode",
            serde_json::json!({"mode":"fullscreen"}),
        )
        .with_control(true),
    );
    model.apply(&PresentationEvent::new(u32::MAX,"question",serde_json::json!({"revision":1,"phase":"blocking","requestId":"ask","questions":[{"id":"file","question":"Choose","options":[{"label":"first"},{"label":"second"}]}]})).with_control(true));
    let screen = rendered_text(&mut model, &mut editor, 80, 24);
    let row = screen.lines().position(|s| s.contains("second")).unwrap() as u16;
    let send = |model: &mut TimelineModel, editor: &mut TextArea, kind, row| {
        runtime::dispatch_chat_mouse(
            model,
            MouseEvent {
                kind,
                row,
                column: 42,
                modifiers: KeyModifiers::NONE,
            },
            editor,
            &TextAreaState::default(),
            &shared,
        );
    };
    for kind in [Up(Left), Down(Left), Drag(Left), Up(Left), Down(Left)] {
        send(&mut model, &mut editor, kind, row);
    }
    send(&mut model, &mut editor, Up(Left), row + 1);
    send(&mut model, &mut editor, Down(Left), row);
    rendered_text(&mut model, &mut editor, 81, 24);
    send(&mut model, &mut editor, Up(Left), row);
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    send(&mut model, &mut editor, Moved, row);
    assert_eq!(model.questions.last().unwrap().option_cursor, 1);
    for kind in [Down(Left), Up(Left), Down(Left), Up(Left)] {
        send(&mut model, &mut editor, kind, row);
    }
    assert!(
        shared.sink.lock().unwrap().drain().is_empty(),
        "selection only opens preview"
    );
    let preview = rendered_text(&mut model, &mut editor, 80, 24);
    assert!(preview.replace(' ', "").contains("整组预览"), "{preview}");
    handle_key(
        &KeyEvent::from(KeyCode::Enter),
        &shared,
        &mut editor,
        &mut model,
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].answers.as_ref().unwrap()[0].selected, ["second"]);
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            "question_settled",
            serde_json::json!({
                "requestId":actions[0].request_id,"revision":1,"outcome":"answered"
            }),
        )
        .with_control(true),
    );
    assert!(!model.has_pending_questions());
}

#[test]
fn question_multi_clicks_cancel_and_only_a_live_confirm_submits() {
    use crate::blocks::QuestionTarget;
    use crossterm::event::{MouseButton::Left, MouseEventKind::*};
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    let shared = SharedState::new();
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            "screen_mode",
            serde_json::json!({"mode":"fullscreen"}),
        )
        .with_control(true),
    );
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            "question",
            serde_json::json!({
                "revision":1,"phase":"blocking","requestId":"ask","questions":[{"id":"file","question":"Choose","multiSelect":true,
                "options":[{"label":"first"},{"label":"second"}]}]
            }),
        )
        .with_control(true),
    );
    let hit = |model: &TimelineModel, target| {
        model
            .questions
            .last()
            .unwrap()
            .layout
            .targets
            .iter()
            .find_map(|(rect, t)| (*t == target).then_some(*rect))
    };
    let click = |model: &mut TimelineModel, editor: &mut TextArea, rect: ratatui::layout::Rect| {
        for kind in [Down(Left), Up(Left)] {
            runtime::dispatch_chat_mouse(
                model,
                MouseEvent {
                    kind,
                    row: rect.y,
                    column: rect.x,
                    modifiers: KeyModifiers::NONE,
                },
                editor,
                &TextAreaState::default(),
                &shared,
            );
        }
    };
    let initial = rendered_text(&mut model, &mut editor, 80, 24);
    assert!(initial.replace(' ', "").contains("[确认]"), "{initial}");
    assert!(hit(&model, QuestionTarget::Confirm).is_none());
    let second = hit(&model, QuestionTarget::Option(1)).unwrap();
    click(&mut model, &mut editor, second);
    let selected = rendered_text(&mut model, &mut editor, 80, 24);
    assert!(selected.contains("●  second"), "{selected}");
    let confirm = hit(&model, QuestionTarget::Confirm).unwrap();
    click(&mut model, &mut editor, second);
    click(&mut model, &mut editor, confirm);
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    assert!(!rendered_text(&mut model, &mut editor, 80, 24).contains('●'));
    assert!(hit(&model, QuestionTarget::Confirm).is_none());
    click(&mut model, &mut editor, second);
    rendered_text(&mut model, &mut editor, 80, 24);
    click(&mut model, &mut editor, confirm);
    assert!(
        shared.sink.lock().unwrap().drain().is_empty(),
        "selection only opens preview"
    );
    let preview = rendered_text(&mut model, &mut editor, 80, 24);
    assert!(preview.replace(' ', "").contains("整组预览"), "{preview}");
    let mut submit = hit(&model, QuestionTarget::Submit).unwrap();
    if (submit.x, submit.y) == (confirm.x, confirm.y) {
        click(&mut model, &mut editor, submit);
        assert!(
            shared.sink.lock().unwrap().drain().is_empty(),
            "double-click must not submit"
        );
    }
    submit.x += submit.width / 2;
    click(&mut model, &mut editor, submit);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].answers.as_ref().unwrap()[0].selected, ["second"]);
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            "question_settled",
            serde_json::json!({
                "requestId":actions[0].request_id,"revision":1,"outcome":"answered"
            }),
        )
        .with_control(true),
    );
}

#[test]
fn compact_question_keeps_hints_when_only_the_footer_overflows() {
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    for (kind, payload) in [
        ("screen_mode", serde_json::json!({"mode":"fullscreen"})),
        (
            "question",
            serde_json::json!({
                "revision":1,"phase":"blocking","requestId":"ask","questions":[{"id":"note","question":"Only freeform"},{"id":"next","question":"Next"}]
            }),
        ),
    ] {
        model.apply(&PresentationEvent::new(u32::MAX, kind, payload).with_control(true));
    }
    for height in [7, 8, 10, 7] {
        let frame = rendered_text(&mut model, &mut editor, 44, height);
        let question = model.questions.last().unwrap();
        assert_eq!(question.scroll_max, 0);
        assert!(!frame.contains("1-2/2"), "{frame}");
        let area = question.layout.area;
        for row in area.y..area.bottom() {
            assert!(
                frame.lines().nth(row as usize).unwrap().starts_with('┃'),
                "{frame}"
            );
        }
        let (skip, _) = question
            .layout
            .targets
            .iter()
            .find(|(_, target)| *target == crate::blocks::QuestionTarget::Skip)
            .unwrap();
        assert!(
            frame
                .lines()
                .nth(skip.y as usize)
                .unwrap()
                .contains("[Skip]"),
            "{frame}"
        );
    }
}

#[test]
fn minimal_preserves_keyboard_actions_when_question_hints_wrap() {
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    for multi in [false, true] {
        let mut model = TimelineModel::new();
        for (kind, payload) in [
            ("screen_mode", serde_json::json!({"mode":"minimal"})),
            (
                "question",
                serde_json::json!({"revision":1,"phase":"blocking","requestId":"ask","questions":[{
                    "id":"pick","question":"Pick test","multiSelect":multi,
                    "options":[{"label":"alpha"},{"label":"beta"}]
                }]}),
            ),
        ] {
            model.apply(&PresentationEvent::new(u32::MAX, kind, payload).with_control(true));
        }
        let lines = model.bounded_blocking_lines(44, 5, true);
        let text = lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            text.contains("s skip") && text.contains("Esc park"),
            "{text}"
        );
        assert!(!text.contains("[Park]"), "{text}");
    }
}

#[test]
fn first_question_click_over_summary_answers_once_and_restores_search() {
    use crossterm::event::{MouseButton::Left, MouseEventKind::*};
    use serde_json::json;
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    let shared = SharedState::new();
    let mut editor = TextArea::new();
    for (seq, kind) in [
        (1, "compaction_start"),
        (2, "compaction_summary"),
        (3, "compaction_end"),
    ] {
        model.apply(&PresentationEvent::new(
            seq,
            kind,
            json!({"compactionId":"A","summary":[{"type":"text","text":"one\n\nneedle"}]}),
        ));
    }
    model.presentation_mut().jump_end();
    model.presentation_mut().open_viewer();
    for ch in "/needle".chars() {
        model
            .presentation_mut()
            .handle_reader_key(&KeyEvent::from(KeyCode::Char(ch)));
    }
    rendered_text(&mut model, &mut editor, 80, 24);
    let query = model.presentation().viewer_search_input_text();
    assert!(query.is_some());
    model.apply(&PresentationEvent::new(u32::MAX,"question",json!({"revision":1,"phase":"blocking","requestId":"ask","questions":[{"id":"file","question":"Choose","options":[{"label":"Stay"},{"label":"Leave"}]}]})).with_control(true));
    let screen = rendered_text(&mut model, &mut editor, 80, 24);
    let row = screen.lines().position(|l| l.contains("Leave")).unwrap() as u16;
    for kind in [Down(Left), Up(Left)] {
        runtime::dispatch_chat_mouse(
            &mut model,
            MouseEvent {
                kind,
                row,
                column: 12,
                modifiers: KeyModifiers::NONE,
            },
            &mut editor,
            &TextAreaState::default(),
            &shared,
        );
    }
    assert!(
        shared.sink.lock().unwrap().drain().is_empty(),
        "selection only opens preview"
    );
    let preview = rendered_text(&mut model, &mut editor, 80, 24);
    assert!(preview.replace(' ', "").contains("整组预览"), "{preview}");
    handle_key(
        &KeyEvent::from(KeyCode::Enter),
        &shared,
        &mut editor,
        &mut model,
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].answers.as_ref().unwrap()[0].selected, ["Leave"]);
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            "question_settled",
            serde_json::json!({
                "requestId":actions[0].request_id,"revision":1,"outcome":"answered"
            }),
        )
        .with_control(true),
    );
    assert_eq!(model.presentation().viewer_search_input_text(), query);
    assert_eq!(
        model.presentation().selected_reader_block_text().as_deref(),
        Some("needle")
    );
}

#[test]
fn incoming_cards_hide_the_selected_patch_view_hint() {
    use crate::tui::selection::{ReadingRuntime, Workspace};
    use crossterm::event::{
        MouseButton::Left,
        MouseEventKind::{Down, Drag, Up},
    };
    use serde_json::json;
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    for card in [
        PresentationEvent::new(
            3,
            kind::APPROVAL_REQUEST,
            json!({"requestId":"ap-test","revision":1,"toolName":"apply_patch","callId":"second","reason":"waiting"}),
        ).with_control(true),
        PresentationEvent::new(
            u32::MAX,
            kind::QUESTION,
            json!({"revision":1,"phase":"blocking","requestId":"second","questions":[
                {"id":"q","question":"Choose","options":[{"label":"Alpha"},{"label":"Beta"}]}
            ]}),
        )
        .with_control(true),
    ] {
        let mut model = TimelineModel::new();
        model.screen_mode = ScreenMode::Fullscreen;
        let mut editor = TextArea::new();
        model.apply(&PresentationEvent::new(
            1,
            kind::TOOL_CALL,
            json!({"name":"apply_patch","callId":"first","view":{"patchPlan":[]}}),
        ));
        model.apply(&PresentationEvent::new(
            2,
            kind::TOOL_RESULT,
            json!({
                "name":"apply_patch","callId":"first","isError":false,
                "rawContent":"Success. Updated the following files:\nM first.txt",
                "rawMeta":{"diffs":[{"path":"first.txt","oldText":"before","newText":"after"}]}
            }),
        ));
        model.presentation.set_display_preset(Some("verbose"));
        let mut terminal = Terminal::new(transcript_mouse_recovery_tests::WritableBackend {
            inner: ratatui::backend::TestBackend::new(130, 40),
        })
        .unwrap();
        let mut ws = Workspace {
            root: &mut model,
            editor: &mut editor,
            shared: &SharedState::new(),
            team: &mut Default::default(),
        };
        let mut reading = ReadingRuntime::default();
        let mut draw = |reading: &mut ReadingRuntime, ws: &mut Workspace<'_>| {
            reading.begin(ws);
            render_frame_reading(
                &mut terminal,
                ws.root,
                ws.editor,
                &mut TextAreaState::default(),
                true,
                Some(reading),
            )
            .unwrap();
            reading.publish(ws);
            buffer_text(terminal.backend().inner.buffer())
        };
        let screen = draw(&mut reading, &mut ws);
        let row = screen
            .lines()
            .position(|line| line.contains("Edit") && line.contains("first.txt"))
            .unwrap();
        let mut mouse = |kind, column| {
            assert!(reading.event(
                &mut ws,
                &Event::Mouse(MouseEvent {
                    kind,
                    column,
                    row: row as u16,
                    modifiers: KeyModifiers::NONE,
                })
            ));
            draw(&mut reading, &mut ws)
        };
        for end in [16, 12] {
            assert!(!mouse(Down(Left), 12).contains("- before"));
            assert!(!mouse(Drag(Left), 16).contains("- before"));
            if end == 12 {
                assert!(!mouse(Drag(Left), 12).contains("- before"));
            }
            let released = mouse(Up(Left), end);
            assert!(!released.contains("- before"), "{released}");
        }
        assert!(!mouse(Down(Left), 12).contains("- before"));
        let selected = mouse(Up(Left), 12);
        assert_eq!(selected.matches("- before").count(), 1, "{selected}");
        assert!(
            selected.contains("- before") && selected.contains("Enter view"),
            "{selected}"
        );
        ws.root.apply(&card);
        let blocked = draw(&mut reading, &mut ws);
        assert!(
            ws.root.card_keyboard() && blocked.contains("- before"),
            "{blocked}"
        );
        assert!(
            !blocked.contains("Enter view") && !blocked.contains("y copy"),
            "{blocked}"
        );
    }
}

#[test]
fn hiding_missing_image_shortcuts_preserves_the_wrapped_title() {
    use serde_json::json;
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.apply(&PresentationEvent::new(1, "turn", json!({"turn":1})));
    model.apply(&PresentationEvent::new(2, "turn", json!({
        "turn":1,"reason":{"kind":"error","error":{"code":"ATTACHMENT_NOT_FOUND","message":"raw"}}
    })));
    let mut editor = TextArea::new();
    let shared = SharedState::new();
    for code in [KeyCode::Char('a'), KeyCode::Left] {
        handle_key(&KeyEvent::from(code), &shared, &mut editor, &mut model);
    }
    for width in [32, 39, 40] {
        let frame = rendered_text(&mut model, &mut editor, width, 12);
        let text: String = frame.split_whitespace().collect();
        assert!(text.contains("Historicalimageattachmentmissing"), "{frame}");
        assert!(text.contains("/new") && !text.contains("Ctrl+E"), "{frame}");
    }
    model.apply(
        &PresentationEvent::new(
            3,
            kind::APPROVAL_REQUEST,
            json!({"requestId":"ap-test","revision":1,"toolName":"bash","reason":"waiting"}),
        )
        .with_control(true),
    );
    let frame = rendered_text(&mut model, &mut editor, 32, 24);
    assert!(
        frame
            .split_whitespace()
            .collect::<String>()
            .contains("Historicalimageattachmentmissing"),
        "{frame}"
    );
    assert!(!frame.contains("Ctrl+E"));
}

#[test]
fn missing_image_hint_tracks_the_error_ctrl_e_will_open() {
    use serde_json::json;
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    let shared = SharedState::new();
    let mut editor = TextArea::new();
    for (turn, message) in [(1, "FIRST"), (2, "SECOND")] {
        model.apply(&PresentationEvent::new(
            turn * 2 - 1,
            "turn",
            json!({"turn":turn}),
        ));
        model.apply(&PresentationEvent::new(turn * 2, "turn", json!({
            "turn":turn,"reason":{"kind":"error","error":{"code":"ATTACHMENT_NOT_FOUND","message":message}}
        })));
    }
    model.apply(&PresentationEvent::new(
        5,
        kind::TOOL_CALL,
        json!({"name":"bash","callId":"tool"}),
    ));
    let check = |model: &mut TimelineModel, editor: &mut TextArea, target: Option<usize>| {
        let frame = rendered_text(model, editor, 130, 32);
        let hints: Vec<_> = frame
            .lines()
            .filter(|row| row.contains("/new"))
            .map(|row| row.contains("Ctrl+E"))
            .collect();
        assert_eq!(hints, [target == Some(0), target == Some(1)], "{frame}");
    };
    check(&mut model, &mut editor, Some(1));
    let press = |model: &mut TimelineModel, editor: &mut TextArea, code| {
        handle_key(&KeyEvent::from(code), &shared, editor, model);
    };
    for code in [KeyCode::Char('a'), KeyCode::Left] {
        press(&mut model, &mut editor, code);
    }
    check(&mut model, &mut editor, None);
    for code in [KeyCode::Right, KeyCode::Tab, KeyCode::End] {
        press(&mut model, &mut editor, code);
    }
    check(&mut model, &mut editor, None);
    for (index, raw) in [(1, "SECOND"), (0, "FIRST")] {
        press(&mut model, &mut editor, KeyCode::Up);
        check(&mut model, &mut editor, Some(index));
        handle_key(
            &KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL),
            &shared,
            &mut editor,
            &mut model,
        );
        assert!(rendered_text(&mut model, &mut editor, 130, 32).contains(raw));
        press(&mut model, &mut editor, KeyCode::Esc);
    }
    press(&mut model, &mut editor, KeyCode::Tab);
    check(&mut model, &mut editor, Some(1));
    model.apply(&PresentationEvent::new(
        6,
        kind::USER_MESSAGE,
        json!({"content":"next"}),
    ));
    check(&mut model, &mut editor, None);
    assert_eq!(editor.text(), "a");
}

#[test]
fn summary_copy_result_only_advertises_readable_details() {
    use serde_json::json;
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    for source in ["stale", "current", "missing"] {
        let mut model = TimelineModel::new();
        model.screen_mode = ScreenMode::Fullscreen;
        let old = model.presentation_mut().open_text_viewer("Old", "Old body");
        model.presentation_mut().close_viewer();
        for (seq, kind) in [
            (1, "compaction_start"),
            (2, "compaction_summary"),
            (3, "compaction_end"),
        ] {
            model.apply(&PresentationEvent::new(
                seq,
                kind,
                json!({"compactionId":"B","summary":[{"type":"text","text":"BRAVO"}]}),
            ));
        }
        model.presentation_mut().jump_end();
        model.presentation_mut().open_viewer();
        let current = model.presentation().reader_opening().unwrap();
        let mut payload = json!({"ok":false,"reason":"Diagnostic\n".repeat(45)});
        if source != "missing" {
            payload["requestId"] =
                json!(if source == "current" { current } else { old }.to_string());
        }
        model.apply(&PresentationEvent::new(u32::MAX, "copy_result", payload).with_control(true));
        let text = rendered_text(&mut model, &mut TextArea::new(), 100, 24);
        assert!(text.contains("Copy failed: Diagnostic"), "{text}");
        assert_eq!(text.contains("Ctrl+. → D"), source != "stale", "{text}");
        assert_eq!(
            model.presentation().viewer_copy_text().as_deref(),
            Some("BRAVO")
        );
    }
}

#[test]
fn summary_receipt_keeps_whole_header_fields_and_restores_them() {
    use serde_json::json;
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    for (seq, kind) in [
        (1, "compaction_start"),
        (2, "compaction_summary"),
        (3, "compaction_end"),
    ] {
        model.apply(&PresentationEvent::new(
            seq,
            kind,
            json!({
                "compactionId":"A","summary":[{"type":"text","text":"ALPHA\n\nSecond block"}]
            }),
        ));
    }
    model.presentation_mut().jump_end();
    model.presentation_mut().open_viewer();
    let mut editor = TextArea::new();
    let original = rendered_text(&mut model, &mut editor, 44, 7);
    assert!(
        original
            .lines()
            .next()
            .unwrap()
            .contains("Compaction summary")
    );
    let id = model.presentation().reader_opening().unwrap();
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            kind::COPY_RESULT,
            json!({
                "ok":true,"scope":"reader block","requestId":id.to_string()
            }),
        )
        .with_control(true),
    );
    let shown = rendered_text(&mut model, &mut editor, 44, 7);
    let header = shown.lines().next().unwrap();
    assert!(header.contains("Copied"), "{shown}");
    assert_eq!(header.split('▍').next().unwrap().trim(), "←Esc");
    assert!(header.ends_with("│  "), "{shown}");
    assert_eq!(
        shown.lines().skip(1).collect::<Vec<_>>(),
        original.lines().skip(1).collect::<Vec<_>>()
    );
    let wide = rendered_text(&mut model, &mut editor, 130, 24);
    assert!(
        wide.contains("Compaction summary") && wide.contains("Copied"),
        "{wide}"
    );
    model.expire_toast(model.toast().unwrap().1 + std::time::Duration::from_secs(4));
    assert_eq!(rendered_text(&mut model, &mut editor, 44, 7), original);
}
