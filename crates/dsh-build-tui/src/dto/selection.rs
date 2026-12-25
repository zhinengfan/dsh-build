use super::{PresentationEvent, TuiAction, kind};

#[derive(Debug, PartialEq, Eq)]
pub enum CopyStatus<'a> {
    Clipboard,
    Sent,
    Failed(&'a str),
}

#[derive(Debug, PartialEq, Eq)]
pub enum SelectionReceipt<'a> {
    Copy {
        request_id: &'a str,
        view: &'a str,
        status: CopyStatus<'a>,
    },
    Quote {
        request_id: &'a str,
        view: &'a str,
        session_id: &'a str,
        generation: i64,
        child_session_id: Option<&'a str>,
        from_seq: u32,
        result: Result<&'a str, &'a str>,
    },
}

impl PresentationEvent {
    pub fn selection_receipt(&self) -> Option<SelectionReceipt<'_>> {
        if self.control != Some(true) || self.seq != u32::MAX {
            return None;
        }
        let payload = &self.payload;
        let view = payload.get("view")?.as_str().filter(|s| !s.is_empty())?;
        let request_id = payload
            .get("requestId")?
            .as_str()
            .filter(|s| !s.is_empty())?;
        let ok = payload.get("ok")?.as_bool()?;
        match self.kind.as_str() {
            kind::COPY_RESULT => Some(SelectionReceipt::Copy {
                request_id,
                view,
                status: match (ok, payload.get("status")?.as_str()?) {
                    (true, "clipboard") => CopyStatus::Clipboard,
                    (true, "sent") => CopyStatus::Sent,
                    (false, "failed") => CopyStatus::Failed(payload.get("reason")?.as_str()?),
                    _ => return None,
                },
            }),
            kind::COMPOSER_QUOTE_RESULT => Some(SelectionReceipt::Quote {
                request_id,
                view,
                session_id: payload.get("sessionId")?.as_str()?,
                generation: payload.get("generation")?.as_i64()?,
                child_session_id: match payload.get("childSessionId") {
                    Some(id) => Some(id.as_str()?),
                    None => None,
                },
                from_seq: payload.get("fromSeq")?.as_u64()?.try_into().ok()?,
                result: if ok {
                    match payload.get("origin")?.as_str()? {
                        "exact" | "projected" => Ok(payload.get("text")?.as_str()?),
                        _ => return None,
                    }
                } else {
                    Err(payload.get("reason")?.as_str()?)
                },
            }),
            _ => None,
        }
    }
}

impl TuiAction {
    pub fn selection_copy(request_id: String, view: String, text: String) -> Self {
        Self {
            r#type: "selection-copy".into(),
            request_id: Some(request_id),
            view: Some(view),
            ..Self::copy(text)
        }
    }
}
