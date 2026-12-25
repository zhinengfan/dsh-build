use crate::dto::{PresentationEvent, TuiAction};
use crate::terminal_env::{Multiplexer, TerminalEnv};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::{self, IsTerminal, Write};
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

// Match ClipboardLane's UTF-8 cap, then check the actual wrapped frame.
const TEXT_LIMIT: usize = 74_991;
const FRAME_LIMIT: usize = 100_000;
type Delivery<T> = Result<T, &'static str>;

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Direct,
    Tmux(usize),
}

fn send(output: &mut impl Write, route: Route, text: &str) -> Delivery<()> {
    let (prefix, suffix, limit) = match route {
        Route::Direct => ("\x1b]52;c;", "\x07", FRAME_LIMIT),
        Route::Tmux(limit) => (
            "\x1bPtmux;\x1b\x1b]52;c;",
            "\x07\x1b\\",
            limit.min(FRAME_LIMIT),
        ),
    };
    let size = prefix.len() + text.len().div_ceil(3) * 4 + suffix.len();
    if text.len() > TEXT_LIMIT || size > limit {
        return Err("too-large");
    }
    let mut frame = String::with_capacity(size);
    frame.push_str(prefix);
    STANDARD.encode_string(text, &mut frame);
    frame.push_str(suffix);
    output
        .write_all(frame.as_bytes())
        .and_then(|()| output.flush())
        .map_err(|_| "write-error")
}

fn receipt(request_id: String, result: Delivery<()>) -> TuiAction {
    TuiAction {
        r#type: "terminal-copy-result".into(),
        request_id: Some(request_id),
        status: Some(if result.is_ok() { "sent" } else { "failed" }.into()),
        reason: result.err().map(String::from),
        ..TuiAction::cancel()
    }
}

fn tmux_route(info: &str) -> Delivery<Route> {
    let fields: Vec<_> = info.trim_end().split(' ').collect();
    let [mode, limit, attached, active, zoomed, focused] = fields.as_slice() else {
        return Err("disconnected");
    };
    if !matches!(*mode, "on" | "all") {
        return Err("disabled");
    }
    if *attached != "1" || *active != "1" || (*zoomed == "1" && *focused != "1") {
        return Err("disconnected");
    }
    limit.parse().map(Route::Tmux).map_err(|_| "disabled")
}

#[cfg(unix)]
fn stdout_device() -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/dev/fd/1").ok().map(|m| m.rdev())
}

#[cfg(not(unix))]
fn stdout_device() -> Option<u64> {
    io::stdout().is_terminal().then_some(0)
}

fn probe_tmux(pane: &str) -> Delivery<Route> {
    let format = concat!(
        "#{pane_tty} #{allow-passthrough} #{input-buffer-size} ",
        "#{session_attached} #{window_active} #{window_zoomed_flag} #{pane_active}"
    );
    let mut child = crate::helper_env::helper("tmux")
        .args(["-N", "display-message", "-p", "-t", pane, format])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| "disconnected")?;
    let start = Instant::now();
    while child.try_wait().map_err(|_| "disconnected")?.is_none() {
        if start.elapsed() >= Duration::from_secs(1) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("timeout");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().map_err(|_| "disconnected")?;
    if !output.status.success() {
        return Err("disconnected");
    }
    let info = std::str::from_utf8(&output.stdout).map_err(|_| "disconnected")?;
    let (tty, options) = info.split_once(' ').ok_or("disconnected")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if Some(std::fs::metadata(tty).map_err(|_| "disconnected")?.rdev()) != stdout_device() {
            return Err("disconnected");
        }
    }
    tmux_route(options)
}

struct Probe {
    id: String,
    text: String,
    route: Receiver<Delivery<Route>>,
}

pub(super) struct TerminalCopy {
    device: Option<u64>,
    pending: Option<Probe>,
}

impl TerminalCopy {
    pub(super) fn new(headless: bool) -> Self {
        Self {
            device: if headless { None } else { stdout_device() },
            pending: None,
        }
    }

    fn connected(&self, closing: bool) -> bool {
        !closing
            && self.device.is_some()
            && io::stdout().is_terminal()
            && self.device == stdout_device()
    }

    pub(super) fn start(
        &mut self,
        event: &PresentationEvent,
        output: &mut impl Write,
        closing: bool,
    ) -> Option<TuiAction> {
        let id = event.payload.get("requestId")?.as_str()?.to_owned();
        let text = event
            .payload
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let env = TerminalEnv::current();
        let result = if event.session_id.is_some()
            || event.seq != u32::MAX
            || text.is_empty()
            || id.is_empty()
        {
            Err("invalid")
        } else if !self.connected(closing) {
            Err("disconnected")
        } else if !env.inline_capable || env.multiplexer == Multiplexer::Zellij {
            Err("disabled")
        } else if self.pending.as_ref().is_some_and(|probe| probe.id == id) {
            // Only the outstanding probe may settle this write.
            return None;
        } else if self.pending.is_some() {
            Err("busy")
        } else if env.multiplexer == Multiplexer::Tmux {
            let (tx, route) = mpsc::channel();
            let probe = std::thread::Builder::new().spawn(move || {
                let result = std::env::var("TMUX_PANE")
                    .map_err(|_| "disconnected")
                    .and_then(|pane| probe_tmux(&pane));
                let _ = tx.send(result);
            });
            if probe.is_ok() {
                self.pending = Some(Probe {
                    id,
                    text: text.to_owned(),
                    route,
                });
                return None;
            }
            Err("disconnected")
        } else {
            send(output, Route::Direct, text)
        };
        Some(receipt(id, result))
    }

    pub(super) fn poll(&mut self, output: &mut impl Write, closing: bool) -> Option<TuiAction> {
        let pending = self.pending.as_ref()?;
        let result = if !self.connected(closing) {
            Err("disconnected")
        } else {
            match pending.route.try_recv() {
                Ok(route) => route.and_then(|route| send(output, route, &pending.text)),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => Err("disconnected"),
            }
        };
        Some(receipt(self.pending.take()?.id, result))
    }
}
