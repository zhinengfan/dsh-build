//! Picker sheet content and pointer hit geometry
//! unified onto `SheetFrameLayout`, `ListSheet`, and `DocDialog`.

use super::*;
use crate::config_picker::{ConfigPicker, PickerKind, PickerRow, scope_badge, scope_label};
use crate::login_picker::{LoginHitRow, LoginPhase, LoginPickerHit, LoginPromptKind};
use crate::model_picker::{ModelHitRow, ModelPickerScope, ModelStage};
use crate::render::sheet::{
    DocButton, DocDialog, DocDialogSource, FormFieldKind, FormRow, FormSheet, FormSheetSource,
    ListSheet, ListSheetRow, ListSheetSource, SheetFrameLayout, SheetFrameSpec, SheetSearchSpec,
    paint_sheet_frame,
};
use crate::resume_picker::{ResumeHitRow, ResumePickerHit};
use crate::tui::modal_sheet::ModalLayer;
use crate::tui::ui_runtime::{UiIntent, UiLeaf};

struct StaticDoc {
    title: String,
    lines: Vec<Line<'static>>,
    scroll: usize,
    buttons: Vec<DocButton>,
    footer: Option<String>,
}

impl StaticDoc {
    fn visible_rows(&self, body: Rect) -> (usize, std::ops::Range<usize>) {
        let total = self.lines(usize::from(body.width)).len();
        let page = usize::from(body.height).min(total);
        let start = self.scroll.min(total - page);
        (total, start..start + page)
    }
}

impl DocDialogSource for StaticDoc {
    fn title(&self) -> String {
        self.title.clone()
    }
    fn lines(&self, width: usize) -> Vec<Line<'static>> {
        wrapped_rows(&self.lines, width.max(1))
    }
    fn scroll(&self) -> usize {
        self.scroll
    }
    fn buttons(&self) -> Vec<DocButton> {
        self.buttons.clone()
    }
    fn footer(&self) -> Option<String> {
        self.footer.clone()
    }
}

pub fn render_rewind_picker_overlay(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
) {
    let Some(picker) = model.rewind_picker.as_ref() else {
        model.rewind_picker_hit = None;
        return;
    };
    if base.height < 4 || base.width < 12 {
        model.rewind_picker_hit = None;
        return;
    }

    if let Some(confirm) = picker.confirm.as_ref() {
        let label = picker
            .turns
            .iter()
            .find(|t| t.boundary == confirm.boundary)
            .map(|t| t.label.as_str())
            .unwrap_or("…");
        let doc = StaticDoc {
            title: tr(k::REWIND_PANEL_TITLE).to_string(),
            lines: vec![Line::from(tw!(k::REWIND_CONFIRM_TITLE, "label" => label))],
            scroll: 0,
            buttons: vec![
                DocButton {
                    label: tr(k::REWIND_CONFIRM_YES).to_string(),
                    selected: confirm.cursor == 0,
                },
                DocButton {
                    label: tr(k::REWIND_CONFIRM_NO).to_string(),
                    selected: confirm.cursor == 1,
                },
            ],
            footer: Some(tr(k::REWIND_CONFIRM_FOOTER).to_string()),
        };
        let boundary = confirm.boundary;
        let selected_btn = confirm.cursor;
        let (layout, button_rects) = DocDialog::render(frame, base, &doc);
        model.rewind_picker_hit = None;
        model.sheet.layout = layout.clone();
        model.sheet.panel = layout.panel;
        model.sheet.runtime.sheet(
            frame.buffer_mut(),
            base,
            layout.panel,
            ModalLayer::Rewind,
            |ctx| {
                for (idx, &area) in button_rects.iter().enumerate() {
                    if area.is_empty() {
                        continue;
                    }
                    let leaf = UiLeaf::click(UiIntent::RewindConfirm(boundary, idx));
                    let leaf = if idx == selected_btn {
                        leaf
                    } else {
                        leaf.hover(area)
                    };
                    leaf.declare(ctx, format!("rewind-confirm:{idx}"), area);
                }
            },
        );
        return;
    }

    struct RewindList<'a> {
        picker: &'a crate::rewind_picker::RewindPicker,
    }
    impl ListSheetSource for RewindList<'_> {
        fn title(&self) -> String {
            tr(k::REWIND_PANEL_TITLE).to_string()
        }
        fn rows(&self) -> Vec<ListSheetRow> {
            self.picker
                .turns
                .iter()
                .enumerate()
                .map(|(i, turn)| ListSheetRow {
                    label: format!("{:<3} {}", turn.turn, turn.label),
                    detail: None,
                    badge: None,
                    selected: i == self.picker.cursor,
                    current: false,
                    indent: 0,
                })
                .collect()
        }
        fn cursor(&self) -> usize {
            self.picker.cursor
        }
        fn footer(&self) -> Option<String> {
            Some(tr(k::REWIND_FOOTER).to_string())
        }
    }

    let mut vp = crate::list_input::ListViewport::default();
    let layout = ListSheet::render(frame, base, &RewindList { picker }, &mut vp);
    let (start, end) = vp.rows().unwrap_or_default();
    let hit_ids: Vec<usize> = (start..end).collect();
    model.rewind_picker_hit = Some(crate::rewind_picker::RewindPickerHit {
        inner: layout.body,
        rows: hit_ids.clone(),
    });
    model.sheet.layout = layout.clone();
    model.sheet.panel = layout.panel;
    let selected = picker.cursor;
    model.sheet.runtime.sheet(
        frame.buffer_mut(),
        base,
        layout.panel,
        ModalLayer::Rewind,
        |ctx| {
            for (offset, &area) in layout.row_rects.iter().enumerate() {
                let Some(&id) = hit_ids.get(offset) else {
                    continue;
                };
                let Some(turn) = picker.turns.get(id) else {
                    continue;
                };
                let leaf = UiLeaf::click(UiIntent::RewindTurn(turn.boundary));
                let leaf = if id == selected {
                    leaf
                } else {
                    leaf.hover(area)
                };
                leaf.declare(ctx, format!("rewind:{offset}"), area);
            }
        },
    );
}

pub fn render_jump_picker_overlay(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
) {
    let Some(picker) = model.jump_picker.as_ref() else {
        return;
    };
    if base.height < 4 || base.width < 12 {
        return;
    }

    struct JumpList<'a> {
        picker: &'a crate::jump_picker::JumpPicker,
    }
    impl ListSheetSource for JumpList<'_> {
        fn title(&self) -> String {
            tr(k::JUMP_PANEL_TITLE).to_string()
        }
        fn rows(&self) -> Vec<ListSheetRow> {
            self.picker
                .rows
                .iter()
                .enumerate()
                .map(|(i, row)| ListSheetRow {
                    label: format!("{:<3} {}", row.turn, row.label),
                    detail: None,
                    badge: None,
                    selected: i == self.picker.cursor,
                    current: false,
                    indent: 0,
                })
                .collect()
        }
        fn cursor(&self) -> usize {
            self.picker.cursor
        }
        fn empty_message(&self) -> Option<String> {
            Some(tr(k::JUMP_EMPTY).to_string())
        }
        fn footer(&self) -> Option<String> {
            Some(tr(k::JUMP_FOOTER).to_string())
        }
    }

    let mut vp = crate::list_input::ListViewport::default();
    let layout = ListSheet::render(frame, base, &JumpList { picker }, &mut vp);
    let (start, end) = vp.rows().unwrap_or_default();
    model.sheet.layout = layout.clone();
    model.sheet.panel = layout.panel;
    model.sheet.runtime.sheet(
        frame.buffer_mut(),
        base,
        layout.panel,
        ModalLayer::Jump,
        |ctx| {
            for (offset, &area) in layout.row_rects.iter().enumerate() {
                let Some(row) = picker.rows.get(start + offset) else {
                    continue;
                };
                UiLeaf::click(UiIntent::JumpTurn(row.turn))
                    .hover(area)
                    .declare(ctx, format!("jump:{offset}"), area);
            }
        },
    );
}

pub fn render_resume_picker_overlay(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
) {
    model.resume_picker_hit = None;
    let base = base.intersection(frame.area());
    if base.width < 12 || base.height < 4 {
        return;
    }
    if model.resume_picker().is_none() {
        return;
    }

    if model.sheet.help == Some(ModalLayer::Resume) {
        let layout = super::overlays::render_help_doc_dialog(
            frame,
            model,
            base,
            ModalLayer::Resume,
            tr(k::RESUME_TITLE),
            &[
                ("↑/↓", tr(k::SHEET_SELECT_ITEM)),
                ("PgUp/PgDn", tr(k::SHEET_SCROLL_PAGE)),
                ("Ctrl+U · Ctrl+D", tr(k::SHEET_RESUME_FILTER_ACTION)),
                ("Tab", tr(k::SHEET_CHANGE_TAB)),
                ("Ctrl+N", tr(k::RESUME_LOAD_MORE)),
                ("F5", tr(k::RESUME_REFRESH_HELP)),
                ("←/→", tr(k::SHEET_RESUME_TREE)),
                ("Ctrl+T", tr(k::SHEET_RESUME_PIN)),
                ("Ctrl+X ×2", tr(k::SHEET_RESUME_ARCHIVE_ACTION)),
                ("Ctrl+R", tr(k::SHEET_RESUME_UNARCHIVE)),
                ("Ctrl+O", tr(k::MODEL_HELP_DETAILS)),
                ("Ctrl+O → d", tr(k::RESUME_DELETE_HELP)),
                ("Ctrl+Y", tr(k::SHEET_RESUME_COPY_ID)),
                ("● / !N", tr(k::SHEET_RESUME_LEGEND)),
            ],
        );
        let more = model.sheet.more;
        model.sheet.runtime.sheet(
            frame.buffer_mut(),
            base,
            layout.panel,
            ModalLayer::Resume,
            |ctx| {
                UiLeaf::default()
                    .scrolling()
                    .declare(ctx, "help-scroll", layout.panel);
                UiLeaf::help().declare(ctx, "more", more);
            },
        );
        return;
    }

    let mode = model.screen_mode;
    let released = model.released_notice().is_some();
    if let Some(picker) = model.resume_picker_mut()
        && let Some(lines) = picker.open_details_lines()
    {
        let mut layout = SheetFrameLayout::page(base, mode);
        layout.body.width = layout.body.width.saturating_sub(2);
        let body = layout.body;
        let rows = wrapped_rows(&lines, usize::from(body.width));
        let total = rows.len();
        picker.detail_page = usize::from(body.height).min(total);
        picker.detail_last = total - picker.detail_page;
        picker.detail_scroll = picker.detail_scroll.min(picker.detail_last);
        let visible = picker.detail_scroll..picker.detail_scroll + picker.detail_page;
        let width = usize::from(body.width);
        let footer = if released {
            super::pages::key_hints(width, &[tr(k::HINT_BACK), tr(k::HINT_SCROLL)])
        } else {
            super::pages::key_hints(
                width,
                &[
                    tr(k::RESUME_DELETE_ACTION),
                    tr(k::WS_RESUME_KEYS),
                    tr(k::HINT_BACK),
                    tr(k::HINT_SCROLL),
                ],
            )
        };
        layout.paint_page(frame, tr(k::RESUME_DETAILS_TITLE), "", &footer, false);
        frame.render_widget(Paragraph::new(rows[visible.clone()].to_vec()), body);
        layout.scrollbar =
            (visible.len() < total).then(|| Rect::new(body.right() + 1, body.y, 1, body.height));
        crate::render::sheet::paint_scroll_thumb(frame, layout.scrollbar, visible, total);
        model.sheet.layout = layout.clone();
        model.sheet.panel = layout.panel;
        model.sheet.more = layout.footer.unwrap_or_default();
        let more = model.sheet.more;
        model.sheet.runtime.sheet(
            frame.buffer_mut(),
            base,
            layout.panel,
            ModalLayer::Resume,
            |ctx| {
                UiLeaf::default()
                    .scrolling()
                    .declare(ctx, "resume-details", body);
                UiLeaf::help().declare(ctx, "more", more);
            },
        );
        return;
    }

    let picker = model.resume_picker().expect("open resume picker");
    let tabs = picker.scope_capsules();
    let scope_badge = tabs
        .iter()
        .find(|(_, selected)| *selected)
        .map(|(label, _)| label.clone());
    let preferred_width = picker
        .sessions
        .iter()
        .map(|row| {
            let title = row.title.as_deref().unwrap_or(&row.session_id);
            let snippet = row.snippet.as_deref().unwrap_or_default();
            UnicodeWidthStr::width(title).max(UnicodeWidthStr::width(snippet)) + 24
        })
        .max()
        .unwrap_or_default()
        .max(42);
    let mut spec = SheetFrameSpec {
        title: tr(k::RESUME_TITLE).into(),
        tabs,
        scope_badge,
        search: Some(SheetSearchSpec {
            query: picker.query.text().into(),
            editor: (!picker.query.is_empty()).then(|| picker.query.clone()),
            placeholder: tr(k::RESUME_SEARCH_PLACEHOLDER).into(),
            focused: true,
        }),
        footer: Some(if picker.archive_confirm.is_some() {
            tr(k::RESUME_ARCHIVE_CONFIRM).into()
        } else {
            format!("{} · {}", tr(k::SHEET_RESUME_COMPACT), tr(k::SHEET_HELP))
        }),
        preferred_rows: (picker.sessions.len() + 2).max(8),
        preferred_width,
        row_count: picker.row_count(),
        ..SheetFrameSpec::default()
    };
    let mut layout = SheetFrameLayout::compute(base, &spec);
    if picker.archive_confirm.is_none()
        && let (Some(area), Some(footer)) = (layout.footer, &mut spec.footer)
    {
        let with_tab = format!(
            "{} · Tab · {}",
            tr(k::SHEET_RESUME_COMPACT),
            tr(k::SHEET_HELP)
        );
        if UnicodeWidthStr::width(with_tab.as_str()) <= usize::from(area.width) {
            *footer = with_tab;
        }
    }
    let mut notes = picker.search_notes(layout.body.width.into());
    notes.extend(picker.scope_unavailable_notes(layout.body.width.into()));
    let more_line = picker.more_line();
    let stamp = picker.search_stamp();
    let mut note_area = layout.reserve_body_tail(
        notes.len() as u16 + u16::from(more_line.is_some()),
        picker.row_count(),
    );
    paint_sheet_frame(frame, &layout, &spec);
    let more_area = more_line.filter(|_| note_area.height > 0).map(|line| {
        let area = Rect::new(note_area.x, note_area.y, note_area.width, 1);
        frame.render_widget(Paragraph::new(line), area);
        note_area.y += 1;
        note_area.height -= 1;
        area
    });
    frame.render_widget(Paragraph::new(notes), note_area);
    if layout.body.is_empty() {
        return;
    }
    let content = picker.render_panel_with(layout.body.width as usize, base.height < 13);
    let end = content.tracked.len().saturating_sub(content.footer_lines);
    let candidates = &content.tracked[content.header_lines..end];
    let mut entries: Vec<Vec<Line<'static>>> = Vec::new();
    let mut hits = Vec::new();
    for (hit, line) in candidates {
        if hits.last() != Some(hit) {
            hits.push(*hit);
            entries.push(Vec::new());
        }
        entries
            .last_mut()
            .expect("entry for row")
            .push(line.clone());
    }
    let heights: Vec<_> = entries.iter().map(Vec::len).collect();
    // Each excerpt uses a second row. Account for it even if the session
    // count alone would fit without a scroll thumb.
    layout.set_row_count(heights.iter().sum());
    let ids: Vec<_> = picker
        .visible_rows()
        .map(|row| row.session_id.clone())
        .collect();
    let picker = model.resume_picker_mut().expect("open resume picker");
    let target = if picker.view_following {
        picker.cursor
    } else {
        picker.viewport_anchor
    };
    let (window, _) = settle_picker_window(
        &heights,
        &mut picker.viewport_anchor,
        target,
        layout.body.height as usize,
    );
    picker.viewport_rows = Some((window.start, window.end));
    let painted: Vec<_> = entries[window.clone()]
        .iter()
        .zip(&hits[window.clone()])
        .flat_map(|(lines, hit)| lines.iter().cloned().map(move |line| (*hit, line)))
        .take(layout.body.height as usize)
        .collect();
    layout.row_rects = (0..painted.len())
        .map(|index| {
            Rect::new(
                layout.body.x,
                layout.body.y + index as u16,
                layout.body.width,
                1,
            )
        })
        .collect();
    let hit_rows: Vec<_> = painted.iter().map(|(hit, _)| *hit).collect();
    frame.render_widget(
        Paragraph::new(
            painted
                .into_iter()
                .map(|(_, line)| line)
                .collect::<Vec<_>>(),
        ),
        layout.body,
    );
    crate::render::sheet::paint_scroll_thumb(frame, layout.scrollbar, window, entries.len());
    let inner = layout
        .search
        .map_or(layout.body, |search| search.union(layout.body));
    let inner = more_area.map_or(inner, |button| inner.union(button));
    let mut reported_hits = vec![ResumeHitRow::None; usize::from(inner.height)];
    if let Some(button) = more_area {
        reported_hits[usize::from(button.y - inner.y)] = ResumeHitRow::More;
    }
    if let Some(search) = layout.search {
        reported_hits[usize::from(search.y - inner.y)] = ResumeHitRow::Search;
    }
    for (&hit, area) in hit_rows.iter().zip(&layout.row_rects) {
        reported_hits[usize::from(area.y - inner.y)] = hit;
    }
    model.resume_picker_hit = Some(ResumePickerHit {
        inner,
        rows: reported_hits,
    });
    model.sheet.layout = layout.clone();
    model.sheet.panel = layout.panel;
    model.sheet.tabs = layout.tabs.clone();
    model.sheet.more = layout.footer.unwrap_or_default();

    let selected = model.resume_picker().unwrap().cursor;
    let tabs = &model.sheet.tabs;
    let more = model.sheet.more;
    model.sheet.runtime.sheet(
        frame.buffer_mut(),
        base,
        layout.panel,
        ModalLayer::Resume,
        |ctx| {
            UiLeaf::help().declare(ctx, "more", more);
            for (index, &tab) in tabs.iter().enumerate() {
                UiLeaf::click(UiIntent::ScopeTab(index)).hover(tab).declare(
                    ctx,
                    format!("scope:{index}"),
                    tab,
                );
            }
            if let Some(search_rect) = layout.search {
                UiLeaf::click(UiIntent::Search)
                    .scrolling()
                    .declare(ctx, "search", search_rect);
            }
            if let Some(button) = more_area {
                UiLeaf::click(UiIntent::ResumeMore(stamp))
                    .hover(button)
                    .scrolling()
                    .declare(ctx, "load-more", button);
            }
            for (offset, (&area, hit)) in layout.row_rects.iter().zip(&hit_rows).enumerate() {
                let ResumeHitRow::Row(row_idx) = *hit else {
                    continue;
                };
                if let Some(id) = ids.get(row_idx) {
                    let leaf = UiLeaf::click(UiIntent::ResumeRow(id.clone())).scrolling();
                    let leaf = if row_idx == selected {
                        leaf
                    } else {
                        leaf.hover(area)
                    };
                    leaf.declare(ctx, format!("session:{id}:{offset}"), area);
                }
            }
        },
    );
}

pub fn render_login_overlay(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
) {
    model.login_picker_hit = None;
    let base = base.intersection(frame.area());
    if base.width < 12 || base.height < 4 {
        return;
    }
    let Some(modal) = model.login() else {
        return;
    };
    let title = if modal.title.trim().is_empty() {
        tr(k::LOGIN_PANEL_TITLE).to_string()
    } else {
        modal.title.trim().to_string()
    };

    if model.sheet.help == Some(ModalLayer::Login) {
        let layout = super::overlays::render_help_doc_dialog(
            frame,
            model,
            base,
            ModalLayer::Login,
            &title,
            &[
                ("↑/↓", tr(k::SHEET_SELECT_ITEM)),
                ("/", tr(k::MODEL_HELP_SEARCH)),
                ("Ctrl+O", tr(k::MODEL_HELP_DETAILS)),
                ("Ctrl+Home/End", tr(k::SHEET_SCROLL_ENDS)),
                ("Enter", tr(k::MODEL_HELP_APPLY)),
            ],
        );
        let more = model.sheet.more;
        model.sheet.runtime.sheet(
            frame.buffer_mut(),
            base,
            layout.panel,
            ModalLayer::Login,
            |ctx| {
                UiLeaf::default()
                    .scrolling()
                    .declare(ctx, "login-scroll", layout.panel);
                UiLeaf::help().declare(ctx, "login-help", more);
            },
        );
        return;
    }

    let listing = modal.phase == LoginPhase::Listing && modal.details.is_none();
    let select = modal.phase == LoginPhase::Prompting
        && modal
            .prompt
            .as_ref()
            .is_some_and(|prompt| prompt.kind == LoginPromptKind::Select);
    if !listing && !select {
        let sections = modal.render_sections_width(None);
        let doc = StaticDoc {
            title,
            lines: sections
                .header
                .into_iter()
                .chain(sections.list)
                .map(|(_, line)| line)
                .collect(),
            scroll: modal.details_viewport.anchor(),
            buttons: Vec::new(),
            footer: sections.tail.last().map(ToString::to_string),
        };
        let (layout, _) = DocDialog::render(frame, base, &doc);
        if modal.details.is_some() {
            let (total, rows) = doc.visible_rows(layout.body);
            let modal = model.login_mut().unwrap();
            modal.set_details_total(total);
            modal.details_viewport.track(rows);
        }
        let can_help = model.sheet_can_open_help(ModalLayer::Login);
        model.sheet.layout = layout.clone();
        model.sheet.panel = layout.panel;
        model.sheet.more = layout.footer.unwrap_or_default();
        model.sheet.runtime.sheet(
            frame.buffer_mut(),
            base,
            layout.panel,
            ModalLayer::Login,
            |ctx| {
                UiLeaf::default()
                    .scrolling()
                    .declare(ctx, "login-scroll", layout.panel);
                if can_help {
                    UiLeaf::help().declare(ctx, "login-help", model.sheet.more);
                }
            },
        );
        return;
    }

    let row_count = if listing {
        modal.rows.len().max(1)
    } else {
        modal
            .prompt
            .as_ref()
            .map_or(1, |prompt| prompt.options.len() + 1)
    };
    let mut spec = SheetFrameSpec {
        title,
        search: listing.then(|| SheetSearchSpec {
            query: modal.filter.text().to_string(),
            placeholder: tr(k::LOGIN_FILTER_PLACEHOLDER).to_string(),
            focused: modal.filter_focused,
            editor: modal.filter_focused.then(|| modal.filter.clone()),
        }),
        footer: Some(String::new()),
        preferred_width: 60,
        preferred_rows: row_count + usize::from(listing && base.height >= 8),
        row_count,
        ..SheetFrameSpec::default()
    };
    let mut layout = SheetFrameLayout::compute(base, &spec);
    let width = usize::from(layout.body.width);
    let sections = modal.render_sections_width(Some(width));
    let mut tail = sections.tail;
    spec.footer = if listing {
        let help = tr(k::SHEET_HELP);
        let short_help = " · ?";
        let full_suffix = format!(" · {help}");
        let controls = modal.listing_footer_fit(Some(if modal.filter_focused {
            width
        } else {
            width.saturating_sub(UnicodeWidthStr::width(short_help))
        }));
        let suffix = if modal.filter_focused {
            ""
        } else if UnicodeWidthStr::width(controls.as_str())
            + UnicodeWidthStr::width(full_suffix.as_str())
            <= width
        {
            full_suffix.as_str()
        } else {
            short_help
        };
        tail.pop();
        Some(format!("{controls}{suffix}"))
    } else {
        tail.pop().map(|line| line.to_string())
    };
    let legend = if listing
        && base.height >= 8
        && let Some(legend) = tail.pop()
        && let Some(footer) = layout.footer
    {
        let reserved = layout.reserve_body_tail(1, sections.list.len());
        if reserved.is_empty() {
            None
        } else {
            layout.footer = Some(reserved);
            Some((legend, footer))
        }
    } else {
        None
    };
    layout.set_row_count(sections.list.len());
    paint_sheet_frame(frame, &layout, &spec);
    if let Some((legend, area)) = legend {
        frame.render_widget(
            Paragraph::new(crate::tui::truncate_line(legend, width)),
            area,
        );
    }
    let (hits, lines): (Vec<_>, Vec<_>) = sections.list.into_iter().unzip();
    let mut viewport = modal.viewport;
    if select {
        viewport.follow();
    }
    ListSheet::paint_rows(frame, &layout, &lines, sections.cursor_line, &mut viewport);
    let (start, end) = viewport.rows().unwrap_or_default();
    let row_ids: Vec<_> = modal.visible_rows().map(|row| row.id.clone()).collect();
    let option_ids: Vec<_> = modal
        .prompt
        .iter()
        .flat_map(|prompt| &prompt.options)
        .map(|option| option.id.clone())
        .collect();
    let revision = modal.revision;
    let selected = sections.cursor_line;
    let modal = model.login_mut().unwrap();
    modal.viewport = viewport;
    model.login_picker_hit = Some(LoginPickerHit {
        inner: layout.body,
        rows: hits[start..end].to_vec(),
    });
    model.sheet.layout = layout.clone();
    model.sheet.panel = layout.panel;
    model.sheet.more = layout.footer.unwrap_or_default();
    let can_help = model.sheet_can_open_help(ModalLayer::Login);
    model.sheet.runtime.sheet(
        frame.buffer_mut(),
        base,
        layout.panel,
        ModalLayer::Login,
        |ctx| {
            UiLeaf::default()
                .scrolling()
                .declare(ctx, "login-scroll", layout.panel);
            if can_help {
                UiLeaf::help().declare(ctx, "login-help", model.sheet.more);
            }
            if let Some(search) = layout.search {
                UiLeaf::click(UiIntent::Search)
                    .scrolling()
                    .declare(ctx, "login-search", search);
            }
            for (&hit, &area) in hits[start..end].iter().zip(&layout.row_rects) {
                let intent = match hit {
                    LoginHitRow::Row(index) => row_ids
                        .get(index)
                        .map(|id| UiIntent::LoginTarget(id.clone())),
                    LoginHitRow::Option(index) => option_ids
                        .get(index)
                        .map(|id| UiIntent::LoginOption(id.clone(), revision)),
                    _ => None,
                };
                if let Some(intent) = intent {
                    let leaf = UiLeaf::click(intent).scrolling();
                    let offset = usize::from(area.y - layout.body.y);
                    let leaf = if start + offset == selected {
                        leaf
                    } else {
                        leaf.hover(area)
                    };
                    leaf.declare(ctx, format!("login:{offset}"), area);
                }
            }
        },
    );
}

/// Settings pins the query and footer, with field and enum hits following the
/// same physical list window.
struct AppearanceForm<'a> {
    picker: &'a ConfigPicker,
    wallet_state: Option<&'a str>,
}

impl FormSheetSource for AppearanceForm<'_> {
    fn title(&self) -> String {
        tr(if self.picker.kind == PickerKind::Display {
            k::CFG_DISPLAY_TITLE
        } else {
            k::CFG_STATUS_TITLE
        })
        .into()
    }

    fn scope_badge(&self) -> Option<String> {
        Some(scope_badge(self.picker.scope()).into())
    }

    fn tabs(&self) -> Vec<(String, bool)> {
        self.picker
            .scopes
            .iter()
            .enumerate()
            .map(|(i, scope)| (scope_label(scope), i == self.picker.scope_selected))
            .collect()
    }

    fn rows(&self) -> Vec<FormRow> {
        let items = self.picker.items_snapshot();
        self.picker
            .rows()
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                let (label, kind, overridden, locked) = match row {
                    PickerRow::Preset => (
                        tr(k::CFG_DISPLAY_PRESET).into(),
                        FormFieldKind::Enum(self.picker.preset_label().into()),
                        self.picker.overridden("preset"),
                        None,
                    ),
                    PickerRow::Group(index) => (
                        self.picker.groups[index].label.clone(),
                        FormFieldKind::Heading,
                        false,
                        None,
                    ),
                    PickerRow::Item(index) => {
                        let item = &self.picker.item_order[index];
                        (
                            item.label.clone(),
                            FormFieldKind::Toggle(items.get(&item.id).copied().unwrap_or(false)),
                            self.picker.overridden(&item.id),
                            item.locked.then(|| tr(k::SETTINGS_LOCK_MARK).into()),
                        )
                    }
                };
                FormRow {
                    label,
                    kind,
                    overridden,
                    locked,
                    selected: index == self.cursor(),
                }
            })
            .collect()
    }

    fn cursor(&self) -> usize {
        self.picker.cursor_line()
    }

    fn pinned_rows(&self) -> usize {
        usize::from(self.picker.kind == PickerKind::Display)
    }

    fn explanation(&self) -> Option<String> {
        self.picker
            .selected_explanation(&self.picker.rows(), self.wallet_state)
            .map(str::to_owned)
            .or_else(|| {
                self.has_overridden()
                    .then(|| tr(k::CFG_OVERRIDE_LEGEND).to_string())
            })
    }

    fn explanations(&self) -> Vec<&str> {
        let mut all: Vec<&str> = self.picker.explanations().collect();
        if self.has_overridden() {
            all.push(tr(k::CFG_OVERRIDE_LEGEND));
        }
        all
    }

    fn footer(&self) -> Option<String> {
        Some(format!(
            "{} · {}",
            tr(self.picker.footer_hint_key()),
            tr(k::SHEET_HELP)
        ))
    }
}

impl AppearanceForm<'_> {
    fn has_overridden(&self) -> bool {
        self.picker.rows().iter().any(|row| match row {
            PickerRow::Preset => self.picker.overridden("preset"),
            PickerRow::Item(index) => self.picker.overridden(&self.picker.item_order[*index].id),
            PickerRow::Group(_) => false,
        })
    }
}

pub fn render_config_picker_overlay(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
) {
    let base = base.intersection(frame.area());
    let Some(picker) = model.picker.as_ref() else {
        return;
    };
    let layer = ModalLayer::Config;
    let mut viewport = picker.viewport;
    let wallet_state = model
        .status_snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.values.get("deepseekBalanceState"))
        .and_then(serde_json::Value::as_str);
    let form = AppearanceForm {
        picker,
        wallet_state,
    };
    if model.sheet.help == Some(layer) {
        let title = form.title();
        let change = match picker.rows().get(picker.cursor_line()) {
            Some(PickerRow::Preset) => Some(("←/→", tr(k::SETTINGS_CYCLE))),
            Some(PickerRow::Item(i)) if !picker.item_order[*i].locked => {
                Some(("Space · Enter", tr(k::SHEET_TOGGLE_VALUE)))
            }
            _ => None,
        };
        render_form_help(
            frame,
            model,
            base,
            layer,
            title,
            change.into_iter().collect(),
        );
        return;
    }
    let (layout, controls) = FormSheet::render(frame, base, &form, &mut viewport);
    let rows = picker.rows();
    let scopes = picker.scopes.clone();
    let items = picker.item_order.clone();
    model.picker.as_mut().expect("open picker").viewport = viewport;
    install_form_layout(model, &layout);
    model
        .sheet
        .runtime
        .sheet(frame.buffer_mut(), base, layout.panel, layer, |ctx| {
            UiLeaf::default()
                .scrolling()
                .declare(ctx, "form-scroll", layout.panel);
            UiLeaf::help().declare(ctx, "form-help", layout.footer.unwrap_or_default());
            for (scope, &tab) in scopes.iter().zip(&layout.tabs) {
                UiLeaf::click(UiIntent::ConfigScope(scope.clone()))
                    .hover(tab)
                    .declare(ctx, format!("scope:{scope}"), tab);
            }
            for (&control, &area) in controls.iter().zip(&layout.row_rects) {
                let row = &rows[control.row];
                match row {
                    PickerRow::Preset => {
                        UiLeaf::click(UiIntent::ConfigPreset(None))
                            .hover(area)
                            .scrolling()
                            .declare(ctx, "preset", area);
                        for (side, arrow) in control.arrows.into_iter().enumerate() {
                            UiLeaf::click(UiIntent::ConfigPreset(Some(side == 0)))
                                .scrolling()
                                .declare(ctx, format!("preset:{side}"), arrow);
                        }
                    }
                    PickerRow::Item(index) => {
                        let id = &items[*index].id;
                        UiLeaf::click(UiIntent::ConfigItem(id.clone(), false))
                            .hover(area)
                            .scrolling()
                            .declare(ctx, format!("item:{id}"), area);
                        UiLeaf::click(UiIntent::ConfigItem(id.clone(), true))
                            .scrolling()
                            .declare(ctx, format!("toggle:{id}"), control.toggle);
                    }
                    PickerRow::Group(_) => {}
                }
            }
        });
}

pub fn render_settings_picker_overlay(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
) {
    let base = base.intersection(frame.area());
    model.settings_picker_hit = None;
    if model.preset_picker.is_some() {
        return;
    }
    let Some(picker) = model.settings_picker() else {
        return;
    };
    let layer = ModalLayer::Settings;
    if model.sheet.help == Some(layer) {
        let extra = if picker.details.is_some() {
            vec![("Esc", tr(k::SHEET_BACK))]
        } else {
            vec![
                ("←/→", tr(k::SETTINGS_CYCLE)),
                ("Space / Enter", tr(k::SHEET_TOGGLE_VALUE)),
                ("Enter", tr(k::SHEET_OPEN_ROW)),
                ("/", tr(k::MODEL_HELP_SEARCH)),
                ("Ctrl+O", tr(k::MODEL_HELP_DETAILS)),
            ]
        };
        render_form_help(
            frame,
            model,
            base,
            layer,
            tr(k::SETTINGS_TITLE).into(),
            extra,
        );
        return;
    }
    let _locale = crate::i18n::LocaleOverride::new(picker.preview_locale());
    if picker.details.is_some() {
        let sections = picker.render_sections(None);
        let lines = sections
            .header
            .into_iter()
            .chain(sections.list)
            .map(|(_, line)| line)
            .collect();
        let doc = StaticDoc {
            title: tr(k::SETTINGS_TITLE).into(),
            lines,
            scroll: picker.details_viewport.anchor(),
            buttons: Vec::new(),
            footer: Some(tr(k::MODEL_DETAILS_FOOTER).into()),
        };
        let (layout, _) = DocDialog::render(frame, base, &doc);
        let total = doc.lines(layout.body.width as usize).len();
        let page = (layout.body.height as usize).min(total);
        if let Some(picker) = model.settings_picker_mut() {
            picker.set_details_total(total);
            let start = doc.scroll.min(total.saturating_sub(page));
            picker.details_viewport.track(start..start + page);
        }
        install_form_layout(model, &layout);
        model
            .sheet
            .runtime
            .sheet(frame.buffer_mut(), base, layout.panel, layer, |ctx| {
                UiLeaf::default()
                    .scrolling()
                    .declare(ctx, "settings-details-scroll", layout.panel);
            });
        return;
    }
    let mut viewport = picker.viewport;
    let (layout, controls) = FormSheet::render(frame, base, picker, &mut viewport);
    let rows = picker.form_hits();
    let rows = controls.iter().map(|control| rows[control.row]).collect();
    model.settings_picker_mut().expect("open settings").viewport = viewport;
    let hit = SettingsPickerHit {
        inner: layout.body,
        rows,
        arrows: controls.iter().map(|control| control.arrows).collect(),
        toggles: controls.iter().map(|control| control.toggle).collect(),
        search: layout.search,
    };
    install_form_layout(model, &layout);
    model
        .sheet
        .runtime
        .sheet(frame.buffer_mut(), base, layout.panel, layer, |ctx| {
            UiLeaf::default()
                .scrolling()
                .declare(ctx, "settings-scroll", layout.panel);
            UiLeaf::help().declare(ctx, "settings-help", layout.footer.unwrap_or_default());
            for (index, &tab) in layout.tabs.iter().enumerate() {
                UiLeaf::click(UiIntent::ScopeTab(index)).hover(tab).declare(
                    ctx,
                    format!("scope:{index}"),
                    tab,
                );
            }
            if let Some(search) = layout.search {
                UiLeaf::click(UiIntent::SettingsRow(SettingsHitRow::Search)).declare(
                    ctx,
                    "settings-search",
                    search,
                );
            }
            for (index, (&row, &area)) in hit.rows.iter().zip(&layout.row_rects).enumerate() {
                if row != SettingsHitRow::None {
                    UiLeaf::click(UiIntent::SettingsRow(row))
                        .scrolling()
                        .hover(area)
                        .declare(ctx, format!("settings:{index}"), area);
                }
                if let SettingsHitRow::Field(field) = row {
                    for (side, arrow) in hit.arrows[index].into_iter().enumerate() {
                        UiLeaf::click(UiIntent::SettingsRow(SettingsHitRow::Cycle {
                            field,
                            reverse: side == 0,
                        }))
                        .scrolling()
                        .declare(
                            ctx,
                            format!("cycle:{index}:{side}"),
                            arrow,
                        );
                    }
                    UiLeaf::click(UiIntent::SettingsRow(SettingsHitRow::Toggle(field)))
                        .scrolling()
                        .declare(ctx, format!("toggle:{index}"), hit.toggles[index]);
                }
            }
        });
    model.settings_picker_hit = Some(hit);
}

pub(super) fn render_settings_parent(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
) {
    if let Some(picker) = model.settings_picker() {
        let mut viewport = picker.viewport;
        FormSheet::render(
            frame,
            base.intersection(frame.area()),
            picker,
            &mut viewport,
        );
    }
    model.settings_picker_hit = None;
}

fn install_form_layout(model: &mut TimelineModel, layout: &SheetFrameLayout) {
    model.sheet.panel = layout.panel;
    model.sheet.more = layout.footer.unwrap_or_default();
    model.sheet.tabs.clone_from(&layout.tabs);
    model.sheet.layout.clone_from(layout);
}

fn render_form_help(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
    layer: ModalLayer,
    title: String,
    extra: Vec<(&str, &str)>,
) {
    let lines = [
        ("↑/↓", tr(k::SHEET_SELECT_ITEM)),
        ("Tab", tr(k::SHEET_CHANGE_TAB)),
    ]
    .into_iter()
    .chain(extra)
    .chain(
        model
            .result_help_available(crate::tui::ResultHelpSource::Sheet(layer))
            .then_some(("D", tr(k::RESULT_READ_HELP))),
    )
    .map(|(key, value)| {
        Line::from(vec![
            Span::styled(key.to_owned(), crate::theme::info()),
            Span::raw(format!("  {value}")),
        ])
    })
    .collect();
    let doc = StaticDoc {
        title,
        lines,
        scroll: model.sheet.help_scroll,
        buttons: Vec::new(),
        footer: Some(tr(k::SHEET_HELP_BACK).into()),
    };
    let (layout, _) = DocDialog::render(frame, base, &doc);
    model.sheet.help_page = layout.body.height.max(1) as usize;
    model.sheet.help_last = doc.lines.len().saturating_sub(model.sheet.help_page);
    model.sheet.help_scroll = model.sheet.help_scroll.min(model.sheet.help_last);
    install_form_layout(model, &layout);
    model
        .sheet
        .runtime
        .sheet(frame.buffer_mut(), base, layout.panel, layer, |ctx| {
            UiLeaf::default()
                .scrolling()
                .declare(ctx, "form-help-scroll", layout.panel);
            UiLeaf::help().declare(ctx, "form-help-back", layout.footer.unwrap_or_default());
        });
}

pub(crate) fn render_model_picker_overlay(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
) {
    model.model_picker_hit = None;
    let base = base.intersection(frame.area());
    if base.width < 12 || base.height < 4 {
        return;
    }
    if model.model_picker().is_none() {
        return;
    }

    if model.model_picker().is_some_and(|p| p.conflict.is_some()) {
        return super::pages::model_image::render(frame, model, base);
    }

    if model.sheet.help == Some(ModalLayer::Model) {
        return super::pages::actions(frame, model, base, ModalLayer::Model);
    }

    let action_row = model.sheet.action_row == Some(ModalLayer::Model);
    let mut layout = SheetFrameLayout::page(base, model.screen_mode);
    let width = usize::from(layout.body.width);
    if let Some(picker) = model.model_picker_mut().filter(|p| p.details.is_some()) {
        // Value rows already wrap at the value column. Wrapping them again loses the indent.
        let rows = picker
            .render_sections(Some(width))
            .list
            .into_iter()
            .map(|(_, line)| line)
            .collect::<Vec<_>>();
        let total = rows.len();
        let count = usize::from(layout.body.height).min(total);
        let start = picker.details_viewport.anchor().min(total - count);
        let visible = start..start + count;
        picker.set_details_total(total);
        picker.details_viewport.track(visible.clone());
        let footer = super::pages::details_keys(width, &picker.details_footer());
        layout.paint_page(frame, tr(k::MODEL_DETAILS_TITLE), "", &footer, false);
        let shown = rows.into_iter().skip(start).take(count).collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(shown), layout.body);
        layout.scrollbar = (count < total)
            .then(|| Rect::new(layout.body.right(), layout.body.y, 1, layout.body.height));
        crate::render::sheet::paint_scroll_thumb(frame, layout.scrollbar, visible, total);
        model.sheet.layout = layout.clone();
        model.sheet.panel = layout.panel;
        model.sheet.more = layout.footer.unwrap_or_default();
        let more = model.sheet.more;
        model.sheet.runtime.sheet(
            frame.buffer_mut(),
            base,
            layout.panel,
            ModalLayer::Model,
            |ctx| {
                UiLeaf::default()
                    .scrolling()
                    .declare(ctx, "details-scroll", layout.body);
                UiLeaf::help().declare(ctx, "more", more);
            },
        );
        return;
    }

    let picker = model.model_picker().unwrap();
    let flat = picker.stage == ModelStage::Flat;
    let profile = picker.scope == Some(ModelPickerScope::Profile);
    let back = if !picker.filter.is_empty() {
        tr(k::MODEL_CLEAR_HINT)
    } else if picker.previous_flat.is_some() || picker.image_only {
        tr(k::MODEL_BACK_HINT)
    } else {
        tr(k::SHEET_CLOSE_HINT)
    };
    use super::pages::{action_keys, key_hints, rule};
    use crate::selection::{display_width, truncate};
    use crate::theme;
    let narrow = width < 56;
    let scope = tr(if profile {
        k::MODEL_SAVED
    } else {
        k::SCOPE_CONVERSATION
    });
    let browse =
        crate::render::tool::single_line(picker.browse_model.as_deref().unwrap_or_default());
    let (title, right) = if flat {
        (
            tr(if picker.image_only {
                k::MODEL_CONFLICT_OTHER
            } else if narrow {
                k::MODEL_SCOPE_TITLE
            } else {
                k::MODEL_PAGE
            })
            .to_owned(),
            scope,
        )
    } else if narrow {
        (
            tr(k::MODEL_EFFORT).to_owned(),
            if profile { scope } else { browse.as_str() },
        )
    } else {
        let title = format!("{} · {}", tr(k::MODEL_EFFORT), browse);
        (
            title,
            if profile {
                scope
            } else {
                tr(k::MODEL_EFFORT_ONLY)
            },
        )
    };
    let can_confirm = picker.can_confirm();
    let confirm = if !can_confirm {
        String::new()
    } else if profile {
        tr(if narrow {
            k::MODEL_SAVE_APPLY_EXIT
        } else {
            k::MODEL_SAVE_APPLY_FOOTER
        })
        .into()
    } else if flat {
        format!("Enter {}", tr(k::PAGE_SELECT))
    } else {
        tr(k::PAGE_ACCEPT).into()
    };
    let footer = if picker.pending_pick.is_some() {
        super::chrome::fitted_hint(layout.body.width, k::MODEL_LOADING_EFFORT, k::PAGE_CANCEL)
            .into()
    } else if action_row || profile || !picker.filter.is_empty() || !can_confirm {
        let keys = key_hints(width, &[&confirm, back]);
        action_keys(
            width,
            &keys,
            action_row,
            picker.filter.is_empty(),
            picker.filter_focused,
            tr(k::MODEL_ACTIONS),
        )
    } else if flat && narrow {
        super::pages::list_footer(width, &confirm, false)
    } else if flat {
        action_keys(
            width,
            &key_hints(width, &[tr(k::PAGE_ARROWS), &confirm]),
            false,
            true,
            false,
            tr(k::MODEL_ACTIONS),
        )
    } else {
        let help = format!("? {}", tr(k::PAGE_HELP));
        if display_width(&confirm) + display_width(back) + display_width(&help) + 4 <= width {
            let move_keys = if width >= 40 { tr(k::PAGE_ARROWS) } else { "" };
            key_hints(width, &[move_keys, &confirm, back, &help])
        } else {
            key_hints(width, &[&confirm, back, &help])
        }
    };
    layout.paint_page(frame, &title, right, &footer, false);
    super::pages::paint_footer_focus(frame, &layout, action_row);

    let heading = picker.catalog_heading(width);
    let entry_height = if flat && heading.is_none() { 2 } else { 1 };
    if layout.body.height >= 7 {
        layout.summary = layout.take_top(2);
        frame.render_widget(
            Paragraph::new(picker.selection_summary(width)),
            layout.summary,
        );
        frame.render_widget(Paragraph::new(rule(width)), layout.take_top(1));
    }
    if flat && picker.scope.is_some() && picker.pending_pick.is_none() && layout.body.height >= 5 {
        let area = layout.take_top(1);
        let labels = [tr(k::SCOPE_CONVERSATION), tr(k::MODEL_SAVED)];
        let mut x = area.x;
        let tight = labels.iter().map(|s| display_width(s) + 2).sum::<usize>() + 1 > width;
        for (i, label) in labels.into_iter().enumerate() {
            let active = profile == (i == 1);
            let label = if tight {
                tr(if i == 0 {
                    k::SCOPE_SHORT_SESSION
                } else {
                    k::SCOPE_SHORT_USER
                })
            } else {
                label
            };
            let text = if active {
                format!("[{label}]")
            } else {
                format!(" {label} ")
            };
            let tab = Rect::new(x, area.y, display_width(&text) as u16, 1);
            let style = if active {
                theme::focus().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                theme::panel_caption()
            };
            frame.render_widget(Paragraph::new(text).style(style), tab);
            layout.tabs.push(tab);
            x = tab.right() + 1;
        }
    }
    if flat {
        let padded = layout.body.height >= 12;
        if padded {
            layout.take_top(1);
        }
        let search = layout.take_top(1);
        if padded {
            layout.take_top(1);
        }
        layout.search = Some(search);
        if !picker.filter_focused || action_row {
            let prompt = if picker.filter.is_empty() {
                tr(k::MODEL_SEARCH_EMPTY).to_owned()
            } else {
                let label = tr(k::MODEL_SEARCH_FOCUS);
                let text = picker
                    .filter
                    .fitted_display(width.saturating_sub(display_width(label)));
                format!("{label}{text}")
            };
            frame.render_widget(Paragraph::new(prompt).style(theme::panel_caption()), search);
        }
        if let Some(heading) = heading
            && layout.body.height >= 4
        {
            frame.render_widget(Paragraph::new(heading), layout.take_top(1));
            frame.render_widget(Paragraph::new(rule(width)), layout.take_top(1));
        }
    }
    // Keep a blank cell between the provider and the scroll thumb. Use the
    // unfiltered capacity so the right column stays put while typing.
    let card_track = flat
        && narrow
        && picker.list_capacity() > usize::from(layout.body.height.saturating_sub(2)) / 2;
    let row_width = width.saturating_sub(usize::from(card_track));
    let mut sections =
        picker.sections_with_focus(Some(row_width), !picker.filter_focused && !action_row);
    sections.tail.pop();
    let mut tail = sections.tail;
    if let Some(warning) = picker.warning() {
        tail.clear();
        let message = crate::render::tool::single_line(warning);
        let lines = wrapped_rows(&[Line::styled(message, theme::page_warning())], width);
        tail.extend(
            lines
                .into_iter()
                .take(3.min(usize::from(layout.body.height.saturating_sub(entry_height)))),
        );
    } else if flat && layout.body.height >= 6 {
        let hint = picker.selected_explanation().unwrap_or_else(|| {
            if can_confirm && display_width(tr(k::MODEL_BROWSE_HINT)) <= width {
                tr(k::MODEL_BROWSE_HINT)
            } else {
                tr(k::MODEL_SEARCH_HINT)
            }
        });
        if !profile || !picker.default_route_can_change() {
            tail.push(Line::styled(
                truncate(&crate::render::tool::single_line(hint), width),
                theme::panel_caption(),
            ));
        } else if tail.is_empty() {
            tail.push(Line::default());
        }
    }
    if !tail.is_empty() && layout.body.height > entry_height {
        if layout.body.height >= entry_height + 2 + tail.len() as u16 {
            tail.insert(0, rule(width));
        }
        let rect = layout.reserve_body_tail(tail.len() as u16, 0);
        frame.render_widget(Paragraph::new(tail), rect);
    }

    // The viewport tracks entries. Both physical lines of a narrow card
    // must scroll, page and hit-test as one model.
    let mut list = layout.body;
    list.height = list.height.min(
        picker
            .list_capacity()
            .saturating_mul(entry_height as usize)
            .min(u16::MAX as usize) as u16,
    );
    layout.body = list;
    let mut viewport = picker.viewport;
    let target = if viewport.following() {
        picker.cursor.cursor()
    } else {
        viewport.anchor()
    };
    let stride = entry_height as usize;
    let heights: Vec<_> = sections.list.chunks(stride).map(<[_]>::len).collect();
    let (window, _) =
        settle_picker_window(&heights, viewport.anchor_mut(), target, list.height.into());
    viewport.track(window.clone());
    let rows =
        &sections.list[window.start * stride..(window.end * stride).min(sections.list.len())];
    frame.render_widget(
        Paragraph::new(rows.iter().map(|(_, l)| l.clone()).collect::<Vec<_>>()),
        list,
    );
    layout.scrollbar = (heights.len() > window.len() && list.height >= 2)
        .then(|| Rect::new(list.right(), list.y, 1, list.height));
    crate::render::sheet::paint_scroll_thumb(frame, layout.scrollbar, window, heights.len());
    let mut hit_rows = Vec::new();
    for (index, group) in rows.chunks(stride).enumerate() {
        hit_rows.push(group[0].0);
        let y = list.y + (index * stride) as u16;
        layout.row_rects.push(Rect::new(
            list.x,
            y,
            list.width,
            (group.len() as u16).min(list.bottom() - y),
        ));
    }
    let picker = model.model_picker_mut().unwrap();
    picker.viewport = viewport;
    if picker.filter_focused
        && !action_row
        && let Some(rect) = layout.search
    {
        model.sheet.search_cursor = Some(super::pages::editor(
            frame,
            rect,
            tr(k::MODEL_SEARCH_FOCUS),
            &picker.filter,
        ));
    }
    let scopes = [
        layout.tabs.first().copied().unwrap_or_default(),
        layout.tabs.get(1).copied().unwrap_or_default(),
    ];
    let inner = layout.search.map_or(list, |search| search.union(list));
    let mut reported_hits = vec![ModelHitRow::None; usize::from(inner.height)];
    if let Some(search) = layout.search {
        reported_hits[usize::from(search.y - inner.y)] = ModelHitRow::Filter;
    }
    for (&hit, area) in hit_rows.iter().zip(&layout.row_rects) {
        let start = usize::from(area.y - inner.y);
        reported_hits[start..start + usize::from(area.height)].fill(hit);
    }
    model.model_picker_hit = Some(crate::model_picker::ModelPickerHit {
        inner,
        body: list,
        scopes,
        rows: reported_hits,
    });
    model.sheet.layout = layout.clone();
    model.sheet.panel = layout.panel;
    model.sheet.tabs = layout.tabs.clone();
    model.sheet.more = layout.footer.unwrap_or_default();

    let picker = model.model_picker.as_ref().unwrap();
    let more = model.sheet.more;
    let selected = picker.cursor.cursor();
    model.sheet.runtime.sheet(
        frame.buffer_mut(),
        base,
        layout.panel,
        ModalLayer::Model,
        |ctx| {
            UiLeaf::help().declare(ctx, "more", more);
            for (index, &tab) in scopes.iter().enumerate() {
                UiLeaf::click(UiIntent::ScopeTab(index)).hover(tab).declare(
                    ctx,
                    format!("scope:{index}"),
                    tab,
                );
            }
            if let Some(search_rect) = layout.search {
                UiLeaf::click(UiIntent::Search).declare(ctx, "filter", search_rect);
            }
            UiLeaf::default()
                .scrolling()
                .declare(ctx, "model-list", layout.body);
            for (&hit, &area) in hit_rows.iter().zip(&layout.row_rects) {
                if let ModelHitRow::Row(row_idx) = hit
                    && let Some(id) = picker.row_identity(row_idx)
                {
                    let leaf = UiLeaf::click(UiIntent::ModelRow(id)).scrolling();
                    let leaf = if row_idx == selected {
                        leaf
                    } else {
                        leaf.hover(area)
                    };
                    leaf.declare(ctx, format!("model:{row_idx}"), area);
                }
            }
        },
    );
}

pub(super) fn render_preset_picker(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
) {
    model.preset_picker_hit.clear();
    let base = base.intersection(frame.area());
    if base.height < 4 || base.width < 12 {
        return;
    }
    if model.preset_picker.is_none() {
        return;
    }

    if model.sheet.help == Some(ModalLayer::Preset) {
        let picker = model.preset_picker.as_ref().expect("open preset picker");
        let mut keys = vec![
            ("↑/↓", tr(k::SHEET_SELECT_ITEM)),
            ("Esc", tr(k::SHEET_BACK)),
        ];
        if !picker.details_open() {
            keys.push(("Enter", tr(k::MODEL_HELP_APPLY)));
            if !picker.default_only {
                keys.push(("Tab", tr(k::SHEET_CHANGE_TAB)));
            }
        }
        if picker.can_toggle_details() && !picker.details_open() {
            keys.push(("Ctrl+O", tr(k::SHEET_VIEW_DETAILS)));
        }
        let layout = super::overlays::render_help_doc_dialog(
            frame,
            model,
            base,
            ModalLayer::Preset,
            tr(k::PRESET_TITLE),
            &keys,
        );
        let more = model.sheet.more;
        model.sheet.runtime.sheet(
            frame.buffer_mut(),
            base,
            layout.panel,
            ModalLayer::Preset,
            |ctx| {
                UiLeaf::default()
                    .scrolling()
                    .declare(ctx, "preset-scroll", layout.panel);
                UiLeaf::help().declare(ctx, "preset-help", more);
            },
        );
        return;
    }

    let details_open = model
        .preset_picker
        .as_ref()
        .is_some_and(|p| p.details_open());
    if details_open {
        let (lines, scroll) = {
            let picker = model.preset_picker.as_ref().unwrap();
            (
                picker.detail_lines(),
                picker.details.as_ref().unwrap().viewport.anchor(),
            )
        };
        let doc = StaticDoc {
            title: tr(k::PRESET_TITLE).to_string(),
            lines,
            scroll,
            buttons: Vec::new(),
            footer: Some(format!("{} · Esc", tr(k::SHEET_BACK))),
        };
        let (layout, _) = DocDialog::render(frame, base, &doc);
        let (total, rows) = doc.visible_rows(layout.body);
        if let Some(details) = model
            .preset_picker
            .as_mut()
            .and_then(|picker| picker.details.as_mut())
        {
            details.rows = total;
            details.viewport.track(rows);
        }
        model.sheet.layout = layout.clone();
        model.sheet.panel = layout.panel;
        model.sheet.more = layout.footer.unwrap_or_default();
        let more = model.sheet.more;
        model.sheet.runtime.sheet(
            frame.buffer_mut(),
            base,
            layout.panel,
            ModalLayer::Preset,
            |ctx| {
                UiLeaf::help().declare(ctx, "preset-help", more);
            },
        );
        return;
    }

    struct PresetList<'a> {
        picker: &'a crate::preset_picker::PresetPicker,
        compact: bool,
    }
    impl ListSheetSource for PresetList<'_> {
        fn title(&self) -> String {
            tr(k::PRESET_TITLE).to_string()
        }
        fn preferred_width(&self) -> usize {
            60
        }
        fn explanation_capacity(&self, width: usize) -> usize {
            self.picker
                .explanations()
                .filter(|_| !self.picker.saving())
                .map(|text| 1 + wrap_line(&Line::from(text.to_owned()), width).len().min(2))
                .max()
                .unwrap_or(0)
        }
        fn explanation(&self) -> Option<&str> {
            self.picker.inline_help()
        }
        fn detail_on_own_line(&self) -> bool {
            true
        }
        fn scope_badge(&self) -> Option<String> {
            if self.picker.default_only && !self.compact {
                return Some(tr(k::PRESET_FUTURE).into());
            }
            self.compact.then(|| {
                tr(if self.picker.default_only || self.picker.save_default {
                    k::SCOPE_SHORT_USER
                } else {
                    k::SCOPE_SHORT_SESSION
                })
                .to_string()
            })
        }
        fn tabs(&self) -> Vec<(String, bool)> {
            if self.picker.saving() {
                Vec::new()
            } else if self.picker.default_only {
                vec![(tr(k::PRESET_FUTURE).to_string(), true)]
            } else {
                vec![
                    (
                        tr(k::SCOPE_CONVERSATION).to_string(),
                        !self.picker.save_default,
                    ),
                    (
                        tr(k::PRESET_SAVE_DEFAULT).to_string(),
                        self.picker.save_default,
                    ),
                ]
            }
        }
        fn rows(&self) -> Vec<ListSheetRow> {
            self.picker
                .rows
                .iter()
                .enumerate()
                .map(|(i, row)| ListSheetRow {
                    label: if self.picker.is_default(row) {
                        format!("{} ●", row.name)
                    } else {
                        row.name.clone()
                    },
                    detail: Some(row.short_description())
                        .filter(|text| !text.is_empty())
                        .map(str::to_owned),
                    badge: None,
                    selected: i == self.picker.cursor,
                    current: self.picker.is_current(row),
                    indent: 0,
                })
                .collect()
        }
        fn cursor(&self) -> usize {
            self.picker.cursor
        }
        fn empty_message(&self) -> Option<String> {
            Some(tr(k::PRESET_NO_ROWS).to_string())
        }
        fn footer(&self) -> Option<String> {
            if self.picker.saving() {
                return Some(tr(k::PRESET_SAVING_DEFAULT).into());
            }
            Some(format!(
                "{} · {}",
                tr(k::SHEET_KEYS_SHORT),
                tr(k::SHEET_HELP)
            ))
        }
    }

    let compact = base.height <= 9 || base.width < 52;
    let mut vp = model.preset_picker.as_ref().unwrap().viewport;
    let layout = {
        let picker = model.preset_picker.as_ref().unwrap();
        ListSheet::render(frame, base, &PresetList { picker, compact }, &mut vp)
    };
    let saving = model.preset_picker.as_ref().unwrap().saving();
    let (start, end) = vp.rows().unwrap_or_default();
    {
        let picker = model.preset_picker.as_mut().unwrap();
        picker.viewport = vp;
        for (offset, &area) in layout.row_rects.iter().enumerate() {
            let idx = start + offset;
            if idx < picker.rows.len() {
                model.preset_picker_hit.push((idx, area));
            }
        }
    }
    model.sheet.layout = layout.clone();
    model.sheet.panel = layout.panel;
    model.sheet.tabs = layout.tabs.clone();
    model.sheet.more = if saving {
        Rect::default()
    } else {
        layout.footer.unwrap_or_default()
    };

    let picker = model.preset_picker.as_ref().unwrap();
    let more = model.sheet.more;
    let tabs = &model.sheet.tabs;
    let hits = &model.preset_picker_hit;
    model.sheet.runtime.sheet(
        frame.buffer_mut(),
        base,
        layout.panel,
        ModalLayer::Preset,
        |ctx| {
            if saving {
                return;
            }
            UiLeaf::default()
                .scrolling()
                .declare(ctx, "preset-scroll", layout.panel);
            UiLeaf::help().declare(ctx, "preset-help", more);
            for (index, &tab) in tabs.iter().enumerate() {
                UiLeaf::click(UiIntent::ScopeTab(index)).hover(tab).declare(
                    ctx,
                    format!("scope:{index}"),
                    tab,
                );
            }
            for &(index, area) in hits {
                let row = &picker.rows[index];
                let leaf = UiLeaf::click(UiIntent::PresetRow(row.id.clone())).scrolling();
                let leaf = if index == picker.cursor {
                    leaf
                } else {
                    leaf.hover(area)
                };
                leaf.declare(ctx, format!("preset:{}", row.id), area);
            }
        },
    );
}

pub(crate) fn render_permission_picker_overlay(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
) {
    let Some(picker) = model.permission_picker.as_ref() else {
        return;
    };
    if base.height < 4 || base.width < 12 {
        return;
    }

    struct PermList<'a> {
        picker: &'a crate::permission_picker::PermissionPicker,
    }
    impl ListSheetSource for PermList<'_> {
        fn title(&self) -> String {
            tr(k::PERMISSION_PANEL_TITLE).to_string()
        }
        fn rows(&self) -> Vec<ListSheetRow> {
            self.picker
                .options
                .iter()
                .enumerate()
                .map(|(i, opt)| {
                    let is_current =
                        self.picker.current_value.as_deref() == Some(opt.value.as_str());
                    let is_danger = self.picker.dangerous.contains(&opt.value);
                    ListSheetRow {
                        label: crate::permission_picker::preset_zh_label(&opt.value, &opt.name),
                        detail: opt.description.clone(),
                        badge: if is_danger {
                            Some(Span::styled(
                                "!",
                                crate::theme::warning().add_modifier(Modifier::BOLD),
                            ))
                        } else if is_current {
                            Some(Span::styled(tr(k::COMMON_CURRENT), crate::theme::muted()))
                        } else {
                            None
                        },
                        selected: i == self.picker.cursor,
                        current: is_current,
                        indent: 0,
                    }
                })
                .collect()
        }
        fn cursor(&self) -> usize {
            self.picker.cursor
        }
        fn empty_message(&self) -> Option<String> {
            Some(tr(k::PERM_PICKER_EMPTY).to_string())
        }
        fn footer(&self) -> Option<String> {
            Some(
                if self.picker.confirm_danger {
                    tr(k::PERM_DANGER_CONFIRM_COMPACT)
                } else {
                    tr(k::PERM_PICKER_FOOTER)
                }
                .to_string(),
            )
        }
    }

    let mut vp = crate::list_input::ListViewport::default();
    let layout = ListSheet::render(frame, base, &PermList { picker }, &mut vp);
    let (start, end) = vp.rows().unwrap_or_default();
    model.sheet.layout = layout.clone();
    model.sheet.panel = layout.panel;
    model.sheet.runtime.sheet(
        frame.buffer_mut(),
        base,
        layout.panel,
        ModalLayer::Permission,
        |ctx| {
            for (offset, &area) in layout.row_rects.iter().enumerate() {
                if let Some(opt) = picker.options.get(start + offset)
                    && opt.selectable
                {
                    UiLeaf::click(UiIntent::PermissionOption(opt.value.clone()))
                        .hover(area)
                        .declare(ctx, format!("permission:{offset}"), area);
                }
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, set_locale};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::backend::TestBackend;
    use serde_json::json;

    fn draw(
        model: &mut TimelineModel,
        width: u16,
        height: u16,
        render: impl FnOnce(&mut crate::terminal::Frame<'_>, &mut TimelineModel, Rect),
    ) -> Vec<String> {
        let mut terminal = crate::terminal::Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render(frame, model, area);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    mod preview_budget;

    #[test]
    fn model_rows_keep_provider_and_identity_in_both_scopes() {
        let description = "This model description stays readable";
        for locale in [Locale::En, Locale::Zh] {
            set_locale(locale);
            let mut model = TimelineModel::new();
            model.model_picker = crate::model_picker::ModelPicker::from_payload(&json!({
                "stage": "flat",
                "current": {"provider": "demo", "model": "flash"},
                "saved": {"provider": "demo", "model": "flash"},
                "models": [
                    {"id": "flash", "provider": "demo", "name": "Demo 3.0 Flash"},
                    {"id": "regular", "provider": "regular", "name": "Regular model", "description": description},
                    {"id": "long", "provider": "overlong-provider".repeat(4), "name": "Very long model name ".repeat(4), "description": description.repeat(8)}
                ],
            }));
            for _ in 0..2 {
                let rows = draw(&mut model, 76, 22, render_model_picker_overlay);
                let row = rows
                    .iter()
                    .find(|row| row.contains("Demo 3.0 Flash"))
                    .unwrap();
                assert!(
                    row.contains("demo")
                        && row.contains('●')
                        && row.replace(' ', "").contains(tr(k::PAGE_UNKNOWN))
                        && row.replace(' ', "").contains(tr(k::MODEL_DEFAULT)),
                    "{row}"
                );
                model.model_picker_mut().unwrap().toggle_scope();
            }

            let narrow = draw(&mut model, 52, 22, render_model_picker_overlay);
            assert!(narrow.iter().any(|row| row.contains("Regular model")));
            let wide = draw(&mut model, 120, 32, render_model_picker_overlay);
            assert!(
                wide.iter()
                    .any(|row| row.contains("Regular model") && !row.contains(description))
                    && !wide.iter().any(|row| row.contains(description))
            );
        }
    }

    #[test]
    fn long_model_names_leave_provider_and_explanation_stable() {
        set_locale(Locale::En);
        let name = "超長名称".repeat(22);
        let description = format!(
            "Long model description {} end-of-description",
            "word ".repeat(70)
        );
        let mut model = TimelineModel::new();
        model.model_picker = crate::model_picker::ModelPicker::from_payload(&json!({
            "stage": "flat",
            "models": [
                {"id": "one", "provider": "overlong-provider".repeat(4), "name": name, "description": description},
                {"id": "two", "provider": "regular", "name": "Regular model", "description": "A readable description"}
            ],
        }));
        let wide = draw(&mut model, 120, 32, render_model_picker_overlay);
        assert_eq!(model.sheet.panel.width, 80);
        assert!(
            wide.iter()
                .any(|row| row.contains("Regular model") && row.contains("regular"))
                && !wide
                    .iter()
                    .any(|row| row.contains("A readable description"))
        );
        let narrow = draw(&mut model, 52, 18, render_model_picker_overlay);
        let panel = model.sheet.panel;
        let bounds = model.model_picker_hit.as_ref().unwrap().body;
        assert!(
            narrow
                .iter()
                .any(|row| row.contains("Long model description"))
                && !narrow.iter().any(|row| row.contains("end-of-description"))
        );
        let press = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let picker = model.model_picker_mut().unwrap();
        picker.handle_key(&press(KeyCode::Down));
        let short = draw(&mut model, 52, 18, render_model_picker_overlay);
        assert!(short.iter().any(|row| row.contains("A readable description") && !row.contains("Regular model")));
        assert_eq!(model.sheet.panel, panel);
        assert_eq!(model.model_picker_hit.as_ref().unwrap().body, bounds);
        let picker = model.model_picker_mut().unwrap();
        picker.handle_key(&press(KeyCode::Up));
        picker.handle_paste("one");
        let selected = picker.cursor.cursor();
        draw(&mut model, 52, 18, render_model_picker_overlay);
        let picker = model.model_picker_mut().unwrap();
        let viewport = picker.viewport;
        picker.handle_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        draw(&mut model, 52, 18, render_model_picker_overlay);
        let picker = model.model_picker_mut().unwrap();
        assert!(picker.handle_key(&press(KeyCode::Tab)).is_none());
        assert!(picker.handle_key(&press(KeyCode::Enter)).is_none());
        picker.handle_key(&press(KeyCode::End));
        let details = draw(&mut model, 52, 18, render_model_picker_overlay);
        assert!(details.iter().any(|row| row.contains("end-of-description")));
        let picker = model.model_picker_mut().unwrap();
        picker.handle_key(&press(KeyCode::Esc));
        assert_eq!(picker.cursor.cursor(), selected);
        assert_eq!(picker.viewport.rows(), viewport.rows());
        assert_eq!(picker.filter.text(), "one");
        draw(&mut model, 52, 18, render_model_picker_overlay);
        assert_eq!(model.sheet.panel, panel);
    }

    #[test]
    fn five_efforts_share_the_catalog_frame_and_confirm_default_before_saving() {
        for locale in [Locale::Zh, Locale::En] {
            set_locale(locale);
            let mut model = TimelineModel::new();
            model.model_picker = crate::model_picker::ModelPicker::from_payload(&json!({
                "stage": "reasoning",
                "provider": "provider",
                "model": "model",
                "efforts": [
                    {"id": "one", "name": "One"},
                    {"id": "two", "name": "Two"},
                    {"id": "three", "name": "Three"},
                    {"id": "four", "name": "Four"}
                ],
            }));
            let rows = draw(&mut model, 120, 32, render_model_picker_overlay);
            let panel = model.sheet.panel;
            assert!(
                panel.width == 80 && panel.height == 24,
                "{panel:?} in {locale:?}"
            );
            assert!(rows.iter().any(|row| row.contains("Four")));
            model.model_picker_mut().unwrap().toggle_scope();
            let rows = draw(&mut model, 120, 32, render_model_picker_overlay);
            assert_eq!(model.sheet.panel.width, panel.width);
            assert_eq!(model.model_picker_hit.as_ref().unwrap().body.height, 5);
            let confirmation = tr(k::MODEL_SAVE_APPLY_FOOTER).replace(' ', "");
            assert!(
                rows.iter()
                    .any(|row| row.replace(' ', "").contains(&confirmation))
            );
        }
    }

    #[test]
    fn preset_explanation_reserves_geometry_without_repeating_the_row_summary() {
        set_locale(Locale::En);
        let mut model = TimelineModel::new();
        model.preset_picker = crate::preset_picker::PresetPicker::from_payload(&json!({
            "current": "a", "defaultId": "a", "defaultOnly": true, "settingsRequest": "settings",
            "window": {"sessionId": "fixture", "generation": 1},
            "rows": [
                {"id": "a", "name": "Standard", "summary": "Standard summary", "description": "Standard full description"},
                {"id": "b", "name": "Creator", "summary": "Creator summary", "description": "Creator full description"},
                {"id": "c", "name": "Minimal", "summary": "Minimal summary", "description": "Minimal full description"},
                {"id": "d", "name": "PTC", "summary": "PTC summary", "description": "PTC full description",
                 "error": "One two three four five six seven eight nine ten eleven twelve thirteen."}
            ],
        }));
        for (width, height) in [(120, 40), (60, 20)] {
            model.preset_picker.as_mut().unwrap().select_id("a");
            let blank = draw(&mut model, width, height, render_preset_picker);
            let rows = model.preset_picker_hit.clone();
            let panel = model.sheet.panel;
            let footer = model.sheet.more;
            assert_eq!(rows.len(), 4);
            assert!(rows.iter().all(|(_, area)| area.height == 2));
            let preview_start = usize::from(rows.last().unwrap().1.bottom());
            let preview_end = usize::from(footer.y);
            let preview_text = |frame: &[String]| {
                frame[preview_start..preview_end]
                    .iter()
                    .filter_map(|line| line.split('│').nth(1))
                    .flat_map(str::split_whitespace)
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            assert!(preview_text(&blank).is_empty());
            model.preset_picker.as_mut().unwrap().select_id("b");
            let explained = draw(&mut model, width, height, render_preset_picker);
            assert_eq!(model.sheet.panel, panel);
            assert_eq!(model.preset_picker_hit, rows);
            assert_eq!(model.sheet.more, footer);
            let preview = preview_text(&explained);
            assert!(
                preview.contains("──────") && preview.contains("Current session keeps its preset."),
                "{preview}"
            );
            assert_eq!(
                explained
                    .iter()
                    .filter(|line| line.contains("Creator summary"))
                    .count(),
                1
            );
            let row = &explained[rows[1].1.y as usize];
            assert!(row.contains("▎") && row.contains("Creator"));
            assert!(!row.contains('●'));
            assert!(explained[rows[0].1.y as usize].contains("Standard ●"));

            model.preset_picker.as_mut().unwrap().select_id("d");
            let wrapped = draw(&mut model, width, height, render_preset_picker);
            assert_eq!(model.sheet.panel, panel);
            assert_eq!(model.preset_picker_hit, rows);
            assert_eq!(model.sheet.more, footer);
            let preview = preview_text(&wrapped);
            assert!(
                preview.contains(
                    "One two three four five six seven eight nine ten eleven twelve thirteen."
                ),
                "{preview}"
            );
        }
    }

    #[test]
    fn preset_details_keep_the_original_selection_and_swallow_submit_and_tab() {
        set_locale(Locale::En);
        let mut model = TimelineModel::new();
        model.preset_picker = crate::preset_picker::PresetPicker::from_payload(&json!({
            "current": "a",
            "defaultId": "a",
            "defaultOnly": false,
            "window": {"sessionId": "fixture", "generation": 1},
            "rows": [
                {"id": "a", "name": "Standard mode", "description": format!("{} end-of-preset-description", "Description ".repeat(66))},
                {"id": "b", "name": "Custom mode", "description": "User description"}
            ],
        }));
        let list = draw(&mut model, 60, 20, render_preset_picker);
        assert!(list.iter().any(|row| row.contains("Standard mode ●")));
        assert!(
            !list
                .iter()
                .any(|row| row.contains("end-of-preset-description"))
        );
        let panel = model.sheet.panel;
        let press = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let picker = model.preset_picker.as_mut().unwrap();
        let viewport = picker.viewport;
        picker.key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        draw(&mut model, 60, 20, render_preset_picker);
        let picker = model.preset_picker.as_mut().unwrap();
        assert!(picker.key(&press(KeyCode::Enter)).is_none());
        assert!(picker.key(&press(KeyCode::Tab)).is_none());
        assert!(picker.pick(1).is_none());
        picker.key(&press(KeyCode::End));
        let details = draw(&mut model, 60, 20, render_preset_picker);
        assert!(
            details
                .iter()
                .any(|row| row.contains("end-of-preset-description"))
        );
        let picker = model.preset_picker.as_mut().unwrap();
        picker.key(&press(KeyCode::Esc));
        assert!(!picker.details_open());
        assert_eq!(picker.cursor, 0);
        assert!(!picker.save_default);
        assert_eq!(picker.viewport.rows(), viewport.rows());
        draw(&mut model, 60, 20, render_preset_picker);
        assert_eq!(model.sheet.panel, panel);
    }

    #[test]
    fn item16_preset_help_shows_details_when_the_selected_row_can_open_it() {
        let press = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let details_key = KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL);
        for (locale, request) in [(Locale::En, None), (Locale::Zh, Some("settings-fixture"))] {
            set_locale(locale);
            let mut model = TimelineModel::new();
            model.preset_picker = crate::preset_picker::PresetPicker::from_payload(&json!({
                "current": "a",
                "defaultId": "a",
                "defaultOnly": request.is_some(),
                "settingsRequest": request,
                "window": {"sessionId": "fixture", "generation": 1},
                "rows": [{"id": "a", "name": "Standard mode", "description": "A short complete preview"}],
            }));
            let list = draw(&mut model, 100, 24, render_preset_picker);
            assert!(
                list.iter()
                    .any(|row| row.contains("A short complete preview"))
            );
            assert!(!list.iter().any(|row| row.contains("Ctrl+O")));
            assert!(model.handle_sheet_help_key(ModalLayer::Preset, &press(KeyCode::Char('?'))));
            let help = draw(&mut model, 100, 24, render_preset_picker);
            let label = tr(k::SHEET_VIEW_DETAILS).replace(' ', "");
            assert!(
                help.iter()
                    .any(|row| { row.contains("Ctrl+O") && row.replace(' ', "").contains(&label) }),
                "{help:?}"
            );
            assert!(model.handle_sheet_help_key(ModalLayer::Preset, &press(KeyCode::Esc)));

            let picker = model.preset_picker.as_mut().unwrap();
            assert!(picker.key(&details_key).is_none());
            assert!(picker.details_open());
            assert!(model.handle_sheet_help_key(ModalLayer::Preset, &press(KeyCode::Char('?'))));
            let details_help = draw(&mut model, 100, 24, render_preset_picker);
            assert!(
                !details_help
                    .iter()
                    .any(|row| row.replace(' ', "").contains(&label))
            );
            assert!(model.handle_sheet_help_key(ModalLayer::Preset, &press(KeyCode::Esc)));
            let picker = model.preset_picker.as_mut().unwrap();
            picker.key(&press(KeyCode::Esc));
            assert!(!picker.details_open());
            assert!(!picker.closed);

            // A pending save suppresses help and Ctrl+O, even if the preview would overflow.
            picker.rows[0].description = "A very long preview. ".repeat(40);
            picker.begin_save("save".into());
            let waiting = draw(&mut model, 60, 24, render_preset_picker);
            assert!(
                !waiting
                    .iter()
                    .any(|row| row.contains("Ctrl+O") || row.contains("Tab"))
            );
            assert!(model.sheet.more.is_empty());
            assert!(!model.handle_sheet_help_key(ModalLayer::Preset, &press(KeyCode::Char('?'))));
            let picker = model.preset_picker.as_mut().unwrap();
            picker.key(&details_key);
            assert!(!picker.details_open());
            model.apply(
                &crate::dto::PresentationEvent::new(
                    u32::MAX,
                    crate::dto::kind::AGENT_PRESET_RESULT,
                    json!({"requestId": "save", "saved": false, "message": "Fixture save error"}),
                )
                .with_control(true),
            );
            let failed = draw(&mut model, 60, 24, render_preset_picker);
            assert!(!failed.iter().any(|row| row.contains("Fixture save error")));
            assert_eq!(model.toast().unwrap().0.text, "Fixture save error");
            assert!(!model.sheet.more.is_empty());
            assert!(model.handle_sheet_help_key(ModalLayer::Preset, &press(KeyCode::Char('?'))));
            let retry_help = draw(&mut model, 60, 24, render_preset_picker);
            assert!(retry_help.iter().any(|row| row.contains("Ctrl+O")));
            assert!(model.handle_sheet_help_key(ModalLayer::Preset, &press(KeyCode::Esc)));

            model.preset_picker.as_mut().unwrap().rows.clear();
            assert!(model.handle_sheet_help_key(ModalLayer::Preset, &press(KeyCode::Char('?'))));
            let empty_help = draw(&mut model, 100, 24, render_preset_picker);
            assert!(!empty_help.iter().any(|row| row.contains("Ctrl+O")));
            assert!(model.handle_sheet_help_key(ModalLayer::Preset, &press(KeyCode::Esc)));
            let picker = model.preset_picker.as_mut().unwrap();
            picker.key(&details_key);
            assert!(!picker.details_open());
        }
    }
}
