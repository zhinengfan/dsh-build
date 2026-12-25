use alacritty_terminal::term::TermMode;
use crossterm::event::{KeyCode, KeyEvent, KeyEventState, KeyModifiers};

pub(super) fn encode_key(key: &KeyEvent, mode: TermMode) -> Option<String> {
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let modifier = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    if modifier == 1
        && key.state.contains(KeyEventState::KEYPAD)
        && mode.contains(TermMode::APP_KEYPAD)
    {
        let code = match key.code {
            KeyCode::Char(ch @ '0'..='9') => Some((b'p' + ch as u8 - b'0') as char),
            KeyCode::Enter => Some('M'),
            KeyCode::Char('.') => Some('n'),
            KeyCode::Char('+') => Some('k'),
            KeyCode::Char('-') => Some('m'),
            KeyCode::Char('*') => Some('j'),
            KeyCode::Char('/') => Some('o'),
            KeyCode::Char('=') => Some('X'),
            _ => None,
        };
        if let Some(code) = code {
            return Some(format!("\x1bO{code}"));
        }
    }
    let cursor = match key.code {
        KeyCode::Up => Some('A'),
        KeyCode::Down => Some('B'),
        KeyCode::Right => Some('C'),
        KeyCode::Left => Some('D'),
        KeyCode::Home => Some('H'),
        KeyCode::End => Some('F'),
        _ => None,
    };
    if let Some(code) = cursor {
        return Some(if modifier != 1 {
            format!("\x1b[1;{modifier}{code}")
        } else if mode.contains(TermMode::APP_CURSOR) {
            format!("\x1bO{code}")
        } else {
            format!("\x1b[{code}")
        });
    }
    if let KeyCode::F(n @ 1..=4) = key.code {
        let code = (b'P' + n - 1) as char;
        return Some(if modifier == 1 {
            format!("\x1bO{code}")
        } else {
            format!("\x1b[1;{modifier}{code}")
        });
    }
    let tilde = match key.code {
        KeyCode::Insert => Some(2),
        KeyCode::Delete => Some(3),
        KeyCode::PageUp => Some(5),
        KeyCode::PageDown => Some(6),
        KeyCode::F(n @ 5..=12) => Some([15, 17, 18, 19, 20, 21, 23, 24][usize::from(n - 5)]),
        _ => None,
    };
    if let Some(code) = tilde {
        return Some(if modifier == 1 {
            format!("\x1b[{code}~")
        } else {
            format!("\x1b[{code};{modifier}~")
        });
    }
    if key.code == KeyCode::BackTab || (key.code == KeyCode::Tab && shift) {
        return Some(if !alt && !ctrl {
            "\x1b[Z".into()
        } else {
            format!("\x1b[1;{}Z", 2 + 2 * u8::from(alt) + 4 * u8::from(ctrl))
        });
    }

    let ch = match key.code {
        KeyCode::Char(ch) if ctrl => match ch.to_ascii_lowercase() {
            c @ 'a'..='z' => (c as u8 - b'a' + 1) as char,
            ' ' | '@' | '2' => '\0',
            '[' | '3' => '\x1b',
            '\\' | '4' => '\x1c',
            ']' | '5' => '\x1d',
            '^' | '6' => '\x1e',
            '_' | '7' => '\x1f',
            '?' | '8' => '\x7f',
            _ => ch,
        },
        KeyCode::Char(ch) => ch,
        KeyCode::Enter => '\r',
        KeyCode::Esc => '\x1b',
        KeyCode::Backspace if ctrl => '\x08',
        KeyCode::Backspace => '\x7f',
        KeyCode::Tab => '\t',
        _ => return None,
    };
    let mut data = String::new();
    if alt {
        data.push('\x1b');
    }
    data.push(ch);
    if ch == '\r' && mode.contains(TermMode::LINE_FEED_NEW_LINE) {
        data.push('\n');
    }
    Some(data)
}
