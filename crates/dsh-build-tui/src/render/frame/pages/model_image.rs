use super::*;
use crate::model_picker::model_field_rows;

pub(in crate::render::frame) fn render(
    frame: &mut Frame<'_>,
    model: &mut TimelineModel,
    area: Rect,
) {
    let mut layout = SheetFrameLayout::page(area, model.screen_mode);
    let Some(prompt) = model.model_picker_mut().and_then(|p| p.conflict.as_mut()) else {
        return;
    };
    let width = usize::from(layout.body.width);
    let labels = [tr(k::MODEL_CONFLICT_BACK), tr(k::MODEL_CONFLICT_OTHER)];
    let rows = button_rows(labels, layout.body.width);
    let narrow = width < 56;
    let title = tr(if narrow {
        k::MODEL_CONFLICT_SHORT
    } else {
        k::MODEL_CONFLICT_TITLE
    });
    let footer = choice_keys(width, rows > 1, tr(k::PAGE_ACCEPT), tr(k::HINT_BACK), false);
    layout.paint_page(frame, title, tr(k::MODEL_CONFLICT_UNSENT), &footer, false);
    let tail = layout.reserve_body_tail(rows, 0);
    let indent = if narrow { 10 } else { 12 };
    let warning = Line::styled(
        prompt.warning(),
        theme::page_warning().add_modifier(Modifier::BOLD),
    );
    let mut rows = wrap_line(&warning, width);
    rows.push(Line::default());
    let mut field = |label: &str, value: &str| {
        rows.extend(model_field_rows(label, indent, value, width));
    };
    field(
        tr(k::MODEL_CONFLICT_TARGET),
        &format!("{}/{}", prompt.provider, prompt.model),
    );
    for (label, values) in [
        (tr(k::MODEL_CONFLICT_DRAFTS), &prompt.drafts),
        (tr(k::MODEL_CONFLICT_QUEUE), &prompt.queued),
    ] {
        for (i, text) in values.iter().enumerate() {
            field(if i == 0 { label } else { "" }, text);
        }
    }
    rows.extend(wrapped_rows(
        &[
            Line::default(),
            Line::styled(tr(k::MODEL_CONFLICT_RETAIN), theme::success()),
            Line::styled(tr(k::MODEL_CONFLICT_HINT), theme::panel_caption()),
        ],
        width,
    ));
    let total = rows.len();
    prompt.total = total;
    let count = usize::from(layout.body.height).min(total);
    let start = prompt.viewport.anchor().min(total - count);
    let visible = start..start + count;
    prompt.viewport.scroll_to(start, total);
    prompt.viewport.track(visible.clone());
    frame.render_widget(Paragraph::new(rows[visible.clone()].to_vec()), layout.body);
    layout.scrollbar = (count < total)
        .then(|| Rect::new(layout.body.right(), layout.body.y, 1, layout.body.height));
    crate::render::sheet::paint_scroll_thumb(frame, layout.scrollbar, visible, total);

    let targets = choice_buttons(
        frame,
        tail,
        labels,
        prompt.choose_images,
        theme::focus(),
        (theme::focus(), theme::selected_button_style()),
    );
    model.sheet.panel = layout.panel;
    model.sheet.more = Rect::default();
    model.sheet.runtime.sheet(
        frame.buffer_mut(),
        area,
        layout.panel,
        ModalLayer::Model,
        |ctx| {
            UiLeaf::default()
                .scrolling()
                .declare(ctx, "image-items", layout.body);
            for (index, rect) in targets.into_iter().enumerate() {
                UiLeaf::click(UiIntent::ModelImageChoice(index == 1))
                    .hover(rect)
                    .declare(ctx, format!("image-choice:{index}"), rect);
            }
        },
    );
    model.sheet.layout = layout;
}
