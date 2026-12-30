use super::{KeyCode, KeyEvent, ListViewport, ModelPicker, ModelStage, TuiAction, Value, k, tr};
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ImageConflict {
    pub(crate) provider: String,
    pub(crate) model: String,
    capability: String,
    pub(crate) drafts: Vec<String>,
    pub(crate) queued: Vec<String>,
    #[serde(skip)]
    pub(crate) choose_images: bool,
    #[serde(skip)]
    pub(crate) viewport: ListViewport,
    #[serde(skip)]
    pub(crate) total: usize,
}

impl ImageConflict {
    pub(crate) fn warning(&self) -> &'static str {
        tr(if self.capability == "unsupported" {
            k::MODEL_TEXT_CONFLICT
        } else {
            k::MODEL_UNKNOWN_CONFLICT
        })
    }

    pub(super) fn scroll(&mut self, delta: isize) {
        self.viewport.wheel(delta, self.total);
    }
}

impl ModelPicker {
    pub(crate) fn show_conflict(&mut self, payload: &Value) {
        self.conflict = serde_json::from_value(payload.clone()).ok();
        self.pending_pick = None;
        self.click.clear();
    }

    pub(super) fn handle_conflict_key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        let conflict = self.conflict.as_mut()?;
        match key.code {
            KeyCode::Left | KeyCode::Up => conflict.choose_images = false,
            KeyCode::Right | KeyCode::Down => conflict.choose_images = true,
            KeyCode::Tab | KeyCode::BackTab => conflict.choose_images = !conflict.choose_images,
            KeyCode::PageUp | KeyCode::PageDown => {
                let delta = conflict.viewport.page_height().unwrap_or(1) as isize;
                conflict.scroll(if key.code == KeyCode::PageUp {
                    -delta
                } else {
                    delta
                });
            }
            KeyCode::Enter if conflict.choose_images => {
                if let Some(flat) = self.previous_flat.take() {
                    *self = *flat;
                }
                if self.snapshot_id.is_none() || self.stage != ModelStage::Flat {
                    self.closed = true;
                    let mut action = TuiAction::command_submit("/model");
                    action.values = Some([("imageOnly".into(), Value::Bool(true))].into());
                    return Some(action);
                }
                self.conflict = None;
                self.image_only = true;
                self.pinned = None;
                self.refilter(None);
                self.filter_focused = self.stage_rows() == 0;
            }
            KeyCode::Esc | KeyCode::Enter => self.closed = true,
            _ => {}
        }
        None
    }
}
