use crate::tui::PendingCommit;

/// One Shell lifecycle block in the timeline. Tracks the latest state
/// and seq for latest-wins display. `executionId` is the durable key.
#[derive(Debug, Clone)]
pub struct ShellBlock {
    pub execution_id: String,
    /// The Rust-origin submissionId from the shell-execute action.
    /// Used for recent-pool cleanup on terminal states.
    pub submission_id: Option<String>,
    /// Bounded command text for display (echoed from the lifecycle event).
    pub command: String,
    /// Working directory for display.
    pub cwd: String,
    /// Current state: queued / running / success / error / denied /
    /// cancelled / dropped.
    pub state: String,
    /// Latest lifecycle seq (older seqs do not overwrite newer states).
    pub seq: u64,
    /// Terminal-only fields (present only when state is a terminal state).
    pub stdout: Option<String>,
    pub stderr: Option<String>,
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
    pub timed_out: Option<bool>,
    pub aborted: Option<bool>,
    pub sandbox: Option<serde_json::Value>,
    pub error_message: Option<String>,
    pub error_code: Option<String>,
    /// Notice delivery state (pending / injected / failed) — present when
    /// a model-facing notice was created for this execution.
    pub notice_delivery: Option<String>,
    /// The messageId of the injected notice (used for user_message
    /// suppression).
    pub message_id: Option<String>,
    /// host-facts: the background job id — present on explicit background
    /// start receipts AND on promoted foreground results (promoteOnTimeout,
    /// recorded by the plugin with the same `background: true` + `jobId`
    /// meta shape). Drives the localized moved-to-background hint row.
    pub job_id: Option<String>,
    /// public lifecycle fact — this execution was launched/promoted to a
    /// job rather than completing as a foreground command. Success here means
    /// the launch was accepted, not that the job completed.
    pub background: Option<bool>,
}

impl ShellBlock {
    /// Parse a `dsh-build/shell` lifecycle event payload into a ShellBlock.
    /// Returns None if the event is malformed (caller falls back to
    /// generic presentation).
    pub fn from_event_payload(payload: &serde_json::Value) -> Option<Self> {
        let obj = payload.as_object()?;
        let execution_id = obj.get("executionId")?.as_str()?;
        let command = obj.get("command")?.as_str()?;
        let cwd = obj.get("cwd")?.as_str()?;
        let state = obj.get("state")?.as_str()?;
        let seq = obj.get("seq")?.as_u64()?;

        // Validate state is a known value.
        let is_valid_state = matches!(
            state,
            "queued" | "running" | "success" | "error" | "denied" | "cancelled" | "dropped"
        );
        if !is_valid_state {
            return None;
        }

        // Terminal-only fields (present only when state is terminal).
        let is_terminal = matches!(
            state,
            "success" | "error" | "denied" | "cancelled" | "dropped"
        );

        // Helper: extract a String field, gated on is_terminal.
        let str_field = |key: &str| {
            is_terminal
                .then(|| obj.get(key).and_then(|v| v.as_str()))
                .flatten()
                .map(|s| s.to_string())
        };
        // Helper: extract a bool field, gated on is_terminal.
        let bool_field = |key: &str| {
            is_terminal
                .then(|| obj.get(key).and_then(|v| v.as_bool()))
                .flatten()
        };
        // Helper: extract an i64 field, gated on is_terminal.
        let int_field = |key: &str| {
            is_terminal
                .then(|| obj.get(key).and_then(|v| v.as_i64()))
                .flatten()
        };

        // submissionId is REQUIRED on every lifecycle event (TS contract).
        // If missing, the event is malformed and we fall back to generic.
        let submission_id = obj
            .get("submissionId")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        if submission_id.is_none() {
            return None;
        }

        Some(Self {
            execution_id: execution_id.to_string(),
            submission_id,
            command: command.to_string(),
            cwd: cwd.to_string(),
            state: state.to_string(),
            seq,
            stdout: str_field("stdout"),
            stderr: str_field("stderr"),
            exit_code: int_field("exitCode").map(|v| v as i32),
            signal: str_field("signal"),
            timed_out: bool_field("timedOut"),
            aborted: bool_field("aborted"),
            sandbox: is_terminal.then(|| obj.get("sandbox").cloned()).flatten(),
            error_message: str_field("errorMessage"),
            error_code: str_field("errorCode"),
            notice_delivery: obj
                .get("noticeDelivery")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            message_id: obj
                .get("messageId")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            job_id: str_field("jobId"),
            background: obj.get("background").and_then(serde_json::Value::as_bool),
        })
    }

    /// Convert this ShellBlock to a PendingCommit::Shell for Minimal mode rendering.
    pub fn to_pending_commit(&self) -> PendingCommit {
        PendingCommit::Shell {
            execution_id: self.execution_id.clone(),
            command: self.command.clone(),
            cwd: self.cwd.clone(),
            state: self.state.clone(),
            stdout: self.stdout.clone(),
            stderr: self.stderr.clone(),
            exit_code: self.exit_code,
            signal: self.signal.clone(),
            timed_out: self.timed_out,
            aborted: self.aborted,
            sandbox: self.sandbox.clone(),
            error_message: self.error_message.clone(),
            error_code: self.error_code.clone(),
            job_id: self.job_id.clone(),
        }
    }
}
