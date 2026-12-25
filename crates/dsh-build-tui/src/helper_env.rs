use std::ffi::OsStr;
use std::process::Command;

fn allowed(key: &OsStr) -> bool {
    matches!(
        key.to_str(),
        Some(
            "PATH"
                | "HOME"
                | "TMPDIR"
                | "LANG"
                | "LC_ALL"
                | "LC_CTYPE"
                | "LC_MESSAGES"
                | "TERM"
                | "TERM_PROGRAM"
                | "TMUX"
                | "TMUX_PANE"
                | "SSH_CLIENT"
                | "SSH_CONNECTION"
                | "SSH_TTY"
        )
    )
}

pub(crate) fn helper(program: &str) -> Command {
    let mut child = Command::new(program);
    child
        .env_clear()
        .envs(std::env::vars_os().filter(|(key, _)| allowed(key)));
    child
}

#[test]
fn filters_helper_credentials() {
    for key in [
        "MODEL_API_KEY",
        "SESSION_TOKEN",
        "SSH_SECRET",
        "LC_PRIVATE_TOKEN",
        "ORCA_TOKEN",
    ] {
        assert!(!allowed(OsStr::new(key)));
    }
    assert!(allowed(OsStr::new("TMUX")));
}
