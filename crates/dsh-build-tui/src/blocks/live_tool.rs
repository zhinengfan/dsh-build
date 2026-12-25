/// One live (uncommitted) tool entry. Commits when its `tool/result` settles
/// (streaming tool result blocks the frontier). `view` is the DSH
/// `ToolCallView` DTO produced by the TS tool presenter.
#[derive(Debug)]
pub(crate) struct LiveTool {
    pub(crate) name: String,
    pub(crate) call_id: String,
    pub(crate) view: Option<serde_json::Value>,
    pub(crate) ok: bool,
    pub(crate) failed: bool,
}
