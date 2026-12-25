//! Unified modal sheet layout (SSOT) and the 3 standard templates:
//! `ListSheet`, `FormSheet`, and `DocDialog`.

pub(crate) mod doc_dialog;
pub(crate) mod form_sheet;
pub(crate) mod frame;
pub(crate) mod list_sheet;

pub(crate) use doc_dialog::{DocButton, DocDialog, DocDialogSource};
pub(crate) use form_sheet::{FormFieldKind, FormRow, FormSheet, FormSheetSource};
pub(crate) use frame::{
    SheetFrameLayout, SheetFrameSpec, SheetSearchSpec, clear_overlay_wide_head, paint_scroll_thumb,
    paint_sheet_frame,
};
pub(crate) use list_sheet::{ListSheet, ListSheetColumnRow, ListSheetRow, ListSheetSource};

pub(crate) use list_sheet::settle_picker_window;
pub use list_sheet::{fit_picker_lines, picker_visible_window};
