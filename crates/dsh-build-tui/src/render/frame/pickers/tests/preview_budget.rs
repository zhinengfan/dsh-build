use super::*;

const FORM_SIZES: [(u16, u16); 5] = [(100, 32), (80, 24), (60, 20), (44, 12), (44, 7)];

#[test]
fn appearance_form_draws_each_target_in_its_hit_rectangle() {
    use crate::config_picker::{ConfigPicker, PickerKind};
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

    for kind in [PickerKind::Display, PickerKind::Status] {
        let payload = json!({
            "catalog": {"groups": [{"label": "Group", "items": [
                {"id": "thinking", "label": "Thinking fixture"}, {"id": "activity", "label": "Activity fixture"}
            ]}]},
            "current": {"items": {"thinking": true}}
        });
        for (width, height) in FORM_SIZES {
            let mut model = TimelineModel::new();
            model.picker = ConfigPicker::from_payload(kind, &payload);
            assert!(model.picker.as_mut().unwrap().select_item("thinking"));
            let painted = draw(&mut model, width, height, render_config_picker_overlay);
            let layout = model.sheet.layout.clone();
            let row = *layout
                .row_rects
                .iter()
                .find(|row| painted[row.y as usize].contains("Thinking fixture"))
                .unwrap();
            assert!(painted[row.y as usize].contains("[✓]"));
            let target = model.sheet.runtime.mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: row.right() - 2,
                row: row.y,
                modifiers: KeyModifiers::NONE,
            });
            assert!(matches!(target, Some(UiIntent::ConfigItem(id, true)) if id == "thinking"));
            assert!(!layout.footer.unwrap().intersects(row));
        }
    }
}

#[test]
fn settings_and_config_titles_keep_compact_scope_and_rows() {
    use crate::config_picker::{ConfigPicker, PickerKind};
    use crate::i18n::LocaleOverride;
    use crate::settings_picker::SettingsPicker;
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    let payload = json!({
        "fields": [
            {"id": "language", "label": "语言测试", "kind": "enum", "value": "system",
             "options": [{"id": "system", "label": "System"}, {"id": "en", "label": "English"}]}
        ]
    });
    let appearance = json!({
        "catalog": {"groups": [{"items": [{"id":"activity","label":"计时测试"}]}]}
    });
    for (width, height) in FORM_SIZES {
        for (index, (label, badge)) in [
            ("当前会话", "[会话]"),
            ("当前项目", "[项目]"),
            ("用户默认", "[默认]"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut model = TimelineModel::new();
            model.settings_picker = SettingsPicker::from_payload(&payload);
            model
                .settings_picker_mut()
                .unwrap()
                .select_scope_choice(index);
            let settings = draw(&mut model, width, height, render_settings_picker_overlay);
            assert!(
                settings
                    .iter()
                    .any(|row| row.replace(' ', "").contains("语言测试"))
            );
            let layout = &model.sheet.layout;
            if width == 44 {
                assert!(
                    settings[layout.header.y as usize]
                        .replace(' ', "")
                        .contains(badge),
                    "{settings:?}"
                );
            } else {
                assert!(
                    settings
                        .iter()
                        .any(|row| row.replace(' ', "").contains(label)),
                    "{settings:?}"
                );
            }
            model.picker = ConfigPicker::from_payload(PickerKind::Status, &appearance);
            model.picker.as_mut().unwrap().select_scope(index);
            let config = draw(&mut model, width, height, render_config_picker_overlay);
            let layout = &model.sheet.layout;
            let target = if width == 44 { badge } else { label };
            assert!(
                config
                    .iter()
                    .any(|row| row.replace(' ', "").contains(target)),
                "{config:?}"
            );
            assert!(!layout.row_rects.is_empty());
        }
    }
}

fn assert_preview(rows: &[String], footer: Rect, body_rows: usize) {
    let footer = usize::from(footer.y);
    let separators: Vec<_> = (footer.saturating_sub(3)..footer)
        .filter(|&y| {
            rows[y]
                .split('│')
                .nth(1)
                .is_some_and(|text| text.contains("──────"))
        })
        .collect();
    if body_rows == 0 {
        assert!(separators.is_empty(), "{rows:?}");
    } else {
        assert_eq!(separators, [footer - body_rows - 1], "{rows:?}");
        assert!(rows[footer - body_rows..footer].iter().all(|row| {
            row.split('│')
                .nth(1)
                .is_some_and(|text| !text.trim().is_empty())
        }));
    }
}

/// Compare physical preview rows with the field text, including the last
/// printable column when a third row must be elided.
fn assert_field_preview(rows: &[String], footer: Rect, width: usize, text: &str) -> String {
    let wrapped = crate::tui::wrap_line(&Line::from(text.to_owned()), width);
    let count = wrapped.len().min(2);
    assert_preview(rows, footer, count);
    let compact = |text: &str| text.split_whitespace().collect::<String>();
    let mut visible = String::new();
    for (index, line) in wrapped.iter().take(count).enumerate() {
        let y = usize::from(footer.y) - count + index;
        let actual = compact(rows[y].split('│').nth(1).unwrap());
        let mut expected = line.to_string();
        if index == 1 && wrapped.len() > 2 {
            let (prefix, _) = crate::tui::truncate_prefix(&expected, width - 1);
            expected = format!("{}…", prefix.trim_end());
        }
        assert_eq!(actual, compact(&expected), "{text}: {rows:?}");
        visible.push_str(&actual);
    }
    visible
}

#[test]
fn config_reclaims_rows_for_long_lists_and_shrinks_short_ones() {
    use crate::config_picker::{ConfigPicker, PickerKind};
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    set_locale(Locale::En);
    for (kind, described, label) in [
        (PickerKind::Display, "thinking", "Thinking fixture"),
        (PickerKind::Status, "activity", "Timing fixture"),
    ] {
        let display = kind == PickerKind::Display;
        let mut items = vec![json!({"id": described, "label": label})];
        items.extend(
            (0..28).map(|i| json!({"id": format!("row-{i}"), "label": format!("Entry {i:02}")})),
        );
        let mut model = TimelineModel::new();
        let payload = |items| json!({"catalog": {"groups": [{"id": "items", "label": "Group", "items": items}]}});
        model.picker = ConfigPicker::from_payload(kind, &payload(items));
        for (w, h) in [(120, 40), (76, 26), (60, 20), (44, 20), (44, 7)] {
            model
                .picker
                .as_mut()
                .unwrap()
                .select_row(usize::from(display) + 1);
            let rows = draw(&mut model, w, h, render_config_picker_overlay);
            let panel = model.sheet.panel;
            let footer = model.sheet.more;
            let visible = model.picker.as_ref().unwrap().viewport.rows().unwrap();
            if h >= 26 {
                assert!(panel.height <= 24);
                assert!(visible.1 - visible.0 >= 12);
                assert!(model.sheet.layout.scrollbar.is_some());
            }
            let target = rows.iter().position(|line| line.contains(label)).unwrap();
            let click = model.sheet.runtime.mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: (panel.x + 9).min(panel.right() - 2),
                row: target as u16,
                modifiers: KeyModifiers::NONE,
            });
            assert!(matches!(click, Some(UiIntent::ConfigItem(id, false)) if id == described));
            if h > 7 {
                let first = usize::from(model.sheet.layout.body.bottom());
                assert!(
                    rows[first..usize::from(footer.y)]
                        .iter()
                        .any(|row| row.contains("──────"))
                );
            } else {
                assert_preview(&rows, footer, 0);
            }
            if h == 7 {
                assert!(
                    rows[usize::from(footer.y)].contains("Enter")
                        && rows[usize::from(footer.y)].contains("Esc")
                );
            }
            model
                .picker
                .as_mut()
                .unwrap()
                .handle_key(&key(KeyCode::Down));
            let rows = draw(&mut model, w, h, render_config_picker_overlay);
            assert_eq!(model.sheet.panel, panel);
            assert_eq!(model.sheet.more, footer);
            let after = model.picker.as_ref().unwrap().viewport.rows().unwrap();
            assert_eq!(after.1 - after.0, visible.1 - visible.0);
            assert_preview(&rows, footer, 0);
        }
        model.picker = ConfigPicker::from_payload(
            kind,
            &payload(vec![json!({"id": described, "label": label})]),
        );
        model
            .picker
            .as_mut()
            .unwrap()
            .select_row(usize::from(display) + 1);
        let rows = draw(&mut model, 120, 40, render_config_picker_overlay);
        let footer = model.sheet.more;
        assert!(model.sheet.panel.height < 14);
        assert!(
            model
                .sheet
                .layout
                .row_rects
                .iter()
                .any(|area| rows[usize::from(area.y)].contains(label))
        );
        let picker = model.picker.as_ref().unwrap();
        let text = picker.selected_explanation(&picker.rows(), None).unwrap();
        assert_field_preview(&rows, footer, model.sheet.layout.body.width.into(), text);

        if !display {
            model.picker = ConfigPicker::from_payload(
                kind,
                &payload(vec![json!({"id": "workdir", "label": "Directory fixture"})]),
            );
            let rows = draw(&mut model, 120, 40, render_config_picker_overlay);
            assert!(model.sheet.panel.height < 10);
            let footer = model.sheet.more;
            assert!(rows[usize::from(footer.y) - 1].contains("Directory fixture"));
            assert_preview(&rows, footer, 0);
        }
    }
}

#[test]
fn config_explanations_are_readable_at_minimum_width() {
    use crate::config_picker::{ConfigPicker, PickerKind};
    use crate::status::StatusSnapshot;
    let payload = json!({
        "catalog": {"groups": [{"id": "items", "label": "Group", "items": [
            {"id": "deepseekBalance", "label": "Balance"},
            {"id": "activity", "label": "Activity"},
            {"id": "queueBadge", "label": "Queue"},
            {"id": "thinking", "label": "Thinking"},
        ]}]}
    });
    for locale in [Locale::En, Locale::Zh] {
        set_locale(locale);
        for kind in [PickerKind::Status, PickerKind::Display] {
            let mut model = TimelineModel::new();
            model.picker = ConfigPicker::from_payload(kind, &payload);
            for state in ["signed-out", "checking", "failed", "stale", "current"] {
                model.status_snapshot = Some(StatusSnapshot {
                    revision: 1,
                    as_of_seq: 0,
                    values: json!({"deepseekBalanceState": state})
                        .as_object()
                        .unwrap()
                        .clone(),
                });
                let count = model.picker.as_ref().unwrap().rows().len();
                for index in 0..count {
                    let picker = model.picker.as_mut().unwrap();
                    picker.select_row(index);
                    let expected = picker.selected_explanation(&picker.rows(), Some(state));
                    let rows = draw(&mut model, 24, 20, render_config_picker_overlay);
                    if let Some(text) = expected {
                        let visible = assert_field_preview(
                            &rows,
                            model.sheet.more,
                            model.sheet.layout.body.width.into(),
                            text,
                        );
                        if text == tr(k::CFG_HELP_ACTIVITY) {
                            let meaning = if locale == Locale::En {
                                "Pausesonconfirm"
                            } else {
                                "待确认时暂停计时"
                            };
                            assert!(visible.starts_with(meaning), "{locale:?}: {visible}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn long_field_reasons_end_the_second_row_with_an_ellipsis_at_24_columns() {
    use crate::settings_picker::SettingsPicker;
    for (locale, reason) in [
        (
            Locale::En,
            "The workspace owner locked this setting for every session in this project.",
        ),
        (
            Locale::Zh,
            "工作区所有者已锁定这项设置，该设置适用于此项目内的所有会话。",
        ),
    ] {
        set_locale(locale);
        let mut model = TimelineModel::new();
        model.settings_picker = SettingsPicker::from_payload(&json!({
            "fields": [{"id": "locked", "label": "Field", "kind": "bool",
                        "value": false, "locked": true, "lockReason": reason}]
        }));
        let rows = draw(&mut model, 24, 20, render_settings_picker_overlay);
        let layout = &model.sheet.layout;
        let visible =
            assert_field_preview(&rows, model.sheet.more, layout.body.width.into(), reason);
        assert!(visible.ends_with('…'), "{rows:?}");
        assert!(!layout.row_rects.is_empty());
    }
}

#[test]
fn settings_preview_uses_page_capacity_across_empty_search() {
    use crate::settings_picker::{SettingsHitRow, SettingsPicker};
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let payload = json!({
        "fields": [
            {"id": "language", "label": "Language row", "kind": "enum", "value": "system",
             "options": [{"id": "system", "label": "System"}, {"id": "en", "label": "English"}]},
            {"id": "theme", "label": "Theme row", "kind": "enum", "value": "catppuccin",
             "options": [{"id": "catppuccin", "label": "Catppuccin"}, {"id": "nord", "label": "Nord"}]},
            {"id": "showDeliverables", "label": "Deliverables row", "kind": "bool", "value": true}
        ],
        "scopes": ["session", "project", "user"], "scope": "user"
    });
    set_locale(Locale::En);
    let mut model = TimelineModel::new();
    model.settings_picker = SettingsPicker::from_payload(&payload);
    let language = draw(&mut model, 60, 20, render_settings_picker_overlay);
    let panel = model.sheet.panel;
    let footer = model.sheet.more;
    let inner = model.settings_picker_hit.as_ref().unwrap().inner;
    let option_rows = &model.settings_picker_hit.as_ref().unwrap().rows;
    let last = option_rows
        .iter()
        .rposition(|row| matches!(row, SettingsHitRow::Field(_)))
        .unwrap()
        + usize::from(inner.y);
    assert!(last < usize::from(model.sheet.layout.body.bottom()));
    assert_preview(&language, footer, 1);
    for body_rows in [2, 0] {
        model
            .settings_picker_mut()
            .unwrap()
            .handle_key(&key(KeyCode::Down));
        let rows = draw(&mut model, 60, 20, render_settings_picker_overlay);
        assert_eq!((model.sheet.panel, model.sheet.more), (panel, footer));
        assert_eq!(model.settings_picker_hit.as_ref().unwrap().inner, inner);
        assert_preview(&rows, footer, body_rows);
    }
    let picker = model.settings_picker_mut().unwrap();
    picker.handle_key(&key(KeyCode::Char('/')));
    assert!(picker.handle_paste("absent"));
    let empty = draw(&mut model, 60, 20, render_settings_picker_overlay);
    assert_eq!((model.sheet.panel, model.sheet.more.y), (panel, footer.y));
    assert_eq!(model.sheet.more, footer);
    assert_eq!(model.settings_picker_hit.as_ref().unwrap().inner, inner);
    assert_preview(&empty, footer, 0);
    let picker = model.settings_picker_mut().unwrap();
    picker.handle_key(&key(KeyCode::Esc));
    draw(&mut model, 60, 20, render_settings_picker_overlay);
    assert_eq!((model.sheet.panel, model.sheet.more), (panel, footer));
    assert_eq!(model.settings_picker_hit.as_ref().unwrap().inner, inner);
}

#[test]
fn model_and_effort_preview_preserve_the_list_and_default_action() {
    use crate::model_picker::ModelPicker;
    let short = "Choose this option.";
    let long = "较长的中文说明用来确认终端按字符格折行并保持候选列表与底部按键在原位";
    set_locale(Locale::En);
    for flat in [true, false] {
        let options = json!([
            {"id": "empty", "provider": "vendor", "name": "Empty entry"},
            {"id": "short", "provider": "vendor", "name": "Short entry", "description": short},
            {"id": "long", "provider": "vendor", "name": "Long entry", "description": long},
        ]);
        let payload = json!({
            "stage": if flat { "flat" } else { "reasoning" },
            "provider": "vendor", "model": "empty",
            "current": {"provider": "vendor", "model": "empty"},
            "saved": {"provider": "vendor", "model": "empty"},
            "models": options, "efforts": options,
        });
        let mut model = TimelineModel::new();
        for (w, h) in [(76, 26), (120, 40), (60, 20), (44, 20), (44, 7)] {
            model.model_picker = ModelPicker::from_payload(&payload);
            let mut last_layout = None;
            for (index, description) in ["", short, long].into_iter().enumerate() {
                let picker = model.model_picker_mut().unwrap();
                picker.cursor.place(index, if flat { 3 } else { 4 });
                let rows = draw(&mut model, w, h, render_model_picker_overlay);
                let hit = model.model_picker_hit.as_ref().unwrap();
                let layout = (model.sheet.panel, model.sheet.more, hit.body);
                if let Some(last) = last_layout {
                    assert_eq!(layout, last);
                }
                last_layout = Some(layout);
                let selected = hit
                    .rows
                    .iter()
                    .position(|row| *row == ModelHitRow::Row(index))
                    .unwrap();
                let content = if flat {
                    &rows[usize::from(model.sheet.more.y - 2)]
                } else {
                    &rows[usize::from(hit.inner.y) + selected]
                };
                if h > 7 && !description.is_empty() {
                    let prefix = description.chars().take(6).collect::<String>();
                    assert!(
                        content.replace(' ', "").contains(&prefix.replace(' ', "")),
                        "{content}"
                    );
                }
                if h > 7 {
                    let divider = rows[usize::from(model.sheet.more.y) - 1].trim();
                    assert!(
                        divider.starts_with("├─") && divider.ends_with("─┤"),
                        "{divider}"
                    );
                    assert_eq!(
                        divider.chars().count(),
                        usize::from(model.sheet.panel.width)
                    );
                }
            }
            if flat {
                model.model_picker_mut().unwrap().handle_paste("zzznomatch");
                let rows = draw(&mut model, w, h, render_model_picker_overlay);
                assert!(!rows.iter().any(|row| row.contains(short)));
                assert_eq!(
                    (
                        model.sheet.panel,
                        model.sheet.more.y,
                        model.model_picker_hit.as_ref().unwrap().body
                    ),
                    last_layout
                        .map(|(panel, footer, list)| (panel, footer.y, list))
                        .unwrap(),
                );
                model.model_picker_mut().unwrap().clear_filter();
            }
            model.model_picker_mut().unwrap().toggle_scope();
            let rows = draw(&mut model, w, h, render_model_picker_overlay);
            let text = rows.join("\n");
            if w == 44 {
                assert!(
                    text.contains("Enter save & apply")
                        && text.contains("Esc")
                        && text.contains("→ actions"),
                    "{text}"
                );
            } else {
                assert!(text.contains("Enter save and apply"), "{text}");
            }
        }
    }
}

#[test]
fn single_saved_model_does_not_reserve_an_unused_route_line() {
    use crate::model_picker::ModelPicker;
    set_locale(Locale::En);
    let mut model = TimelineModel::new();
    model.model_picker = ModelPicker::from_payload(&json!({
        "stage": "flat",
        "scope": "profile",
        "saved": {"provider": "vendor", "model": "model"},
        "models": [{"id": "model", "provider": "vendor", "name": "Single model"}],
    }));
    let rows = draw(&mut model, 76, 26, render_model_picker_overlay);
    let hit = model.model_picker_hit.as_ref().unwrap();
    assert_eq!(hit.body.height, 1);
    assert_eq!(
        hit.body.y,
        hit.inner.y + 4,
        "the search gutter, column headings and divider separate search and results"
    );
    let row = &rows[usize::from(hit.body.y)];
    assert!(
        row.contains("Single model")
            && row.contains("vendor")
            && row.contains("Default")
            && !row.contains('●')
    );
    assert!(
        !rows
            .iter()
            .any(|row| row.contains('→') && row.contains("vendor"))
    );
    assert!(rows[usize::from(model.sheet.more.y)].contains("Enter save and apply"));
}

#[test]
fn default_model_and_effort_footers_show_save_and_escape_in_both_languages() {
    use crate::model_picker::ModelPicker;

    for locale in [Locale::Zh, Locale::En] {
        set_locale(locale);
        for stage in ["flat", "reasoning"] {
            let mut model = TimelineModel::new();
            model.model_picker = ModelPicker::from_payload(&json!({
                "stage": stage,
                "scope": "profile",
                "provider": "vendor", "model": "model",
                "current": {"provider": "vendor", "model": "model", "reasoningEffort": "high"},
                "saved": {"provider": "vendor", "model": "model"},
                "models": [{"id": "model", "provider": "vendor", "name": "Selected model"}],
                "efforts": [{"id": "high", "name": "High"}],
            }));
            for (width, height) in [(44, 7), (76, 26)] {
                let rows = draw(&mut model, width, height, render_model_picker_overlay);
                let footer = model.sheet.more;
                let text = &rows[usize::from(footer.y)];
                let compact_text = text.replace(' ', "");
                let save = if height == 7 {
                    k::MODEL_SAVE_APPLY_EXIT
                } else {
                    k::MODEL_SAVE_APPLY_FOOTER
                };
                assert!(
                    compact_text.contains(&tr(save).replace(' ', ""))
                        && compact_text.contains(&tr(k::SHEET_CLOSE_HINT).replace(' ', ""))
                        && compact_text.contains(tr(k::MODEL_ACTIONS)),
                    "{locale:?}, {stage}, {width}x{height}: {text}"
                );
                if height == 7 {
                    assert_preview(&rows, footer, 0);
                }
            }
        }
    }
}

#[test]
fn multiline_preset_list_keeps_scrollbar_when_rows_fit_but_physical_lines_overflow() {
    use crate::i18n::LocaleOverride;
    use crate::preset_picker::PresetPicker;
    let _locale = LocaleOverride::new(Some(Locale::En));
    let rows: Vec<_> = (0..8)
        .map(|i| {
            json!({
                "id": format!("p{i}"),
                "name": format!("Preset {i}"),
                "description": format!("Description for preset {i}")
            })
        })
        .collect();
    let payload = json!({
        "defaultId": "p0",
        "defaultOnly": false,
        "window": {"sessionId": "parent", "generation": 1},
        "rows": rows
    });
    let mut model = TimelineModel::new();
    model.preset_picker = Some(PresetPicker::from_payload(&payload).expect("valid preset roster"));
    let painted = draw(&mut model, 80, 20, render_preset_picker);
    let layout = model.sheet.layout.clone();
    let picker = model.preset_picker.as_ref().unwrap();
    assert!(
        picker.rows.len() <= usize::from(layout.body.height),
        "entry count fits body rows: {} <= {}",
        picker.rows.len(),
        layout.body.height
    );
    assert!(
        picker.rows.len() * 2 > usize::from(layout.body.height),
        "two-line descriptions overflow body: {} > {}",
        picker.rows.len() * 2,
        layout.body.height
    );
    assert!(
        layout.scrollbar.is_some(),
        "multiline preset list keeps scrollbar when physical lines overflow"
    );
    let track = layout.scrollbar.unwrap();
    let painted_thumb = painted.iter().enumerate().any(|(y, line)| {
        y >= usize::from(track.y)
            && y < usize::from(track.bottom())
            && line.chars().nth(usize::from(track.x)) == Some('▏')
    });
    assert!(painted_thumb, "scrollbar thumb is painted: {painted:?}");
}
