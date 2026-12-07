//! Raw-mode terminal lifecycle (RAII restore on drop) and ANSI key decoding.

use std::io::Write;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Esc,
    Tab,
    BackTab,
    Backspace,
    Char(char),
    Ctrl(char),
}

/// Decode one key event from raw terminal input bytes, returning `(Key, bytes_consumed)`.
pub fn decode_key(buf: &[u8]) -> Option<(Key, usize)> {
    if buf.is_empty() {
        return None;
    }
    match buf[0] {
        b'\r' | b'\n' => Some((Key::Enter, 1)),
        b'\t' => Some((Key::Tab, 1)),
        0x7f | 0x08 => Some((Key::Backspace, 1)),
        0x03 => Some((Key::Ctrl('c'), 1)),
        0x04 => Some((Key::Ctrl('d'), 1)),
        0x0c => Some((Key::Ctrl('l'), 1)),
        0x1b => {
            if buf.len() >= 3 && buf[1] == b'[' {
                let key = match buf[2] {
                    b'A' => Key::Up,
                    b'B' => Key::Down,
                    b'C' => Key::Right,
                    b'D' => Key::Left,
                    b'Z' => Key::BackTab,
                    _ => return Some((Key::Esc, 3)),
                };
                Some((key, 3))
            } else {
                Some((Key::Esc, 1))
            }
        }
        b if (0x01..=0x1a).contains(&b) => Some((Key::Ctrl((b'a' + (b - 1)) as char), 1)),
        _ => {
            let s = std::str::from_utf8(buf).ok().or_else(|| {
                (1..=buf.len().min(4))
                    .rev()
                    .find_map(|len| std::str::from_utf8(&buf[..len]).ok())
            })?;
            let ch = s.chars().next()?;
            Some((Key::Char(ch), ch.len_utf8()))
        }
    }
}

#[cfg(unix)]
pub fn terminal_size() -> (u16, u16) {
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_col > 0 && ws.ws_row > 0 {
            return (ws.ws_col, ws.ws_row);
        }
    }
    (100, 32)
}

#[cfg(not(unix))]
pub fn terminal_size() -> (u16, u16) {
    (100, 32)
}

#[cfg(unix)]
pub struct RawTerminal {
    orig: libc::termios,
    raw_enabled: bool,
}

#[cfg(not(unix))]
pub struct RawTerminal;

impl RawTerminal {
    #[cfg(unix)]
    pub fn enter() -> anyhow::Result<Self> {
        let mut orig: libc::termios = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut orig) };
        let raw_enabled = if rc == 0 {
            let mut raw = orig;
            unsafe { libc::cfmakeraw(&mut raw) };
            // Non-blocking read with 50ms timeout so resize/SSE events stay sub-10ms responsive.
            raw.c_cc[libc::VMIN] = 0;
            raw.c_cc[libc::VTIME] = 1;
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) == 0 }
        } else {
            false
        };
        let mut out = std::io::stdout();
        let _ = out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H");
        let _ = out.flush();
        Ok(Self { orig, raw_enabled })
    }

    #[cfg(not(unix))]
    pub fn enter() -> anyhow::Result<Self> {
        let mut out = std::io::stdout();
        let _ = out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H");
        let _ = out.flush();
        Ok(Self)
    }
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        #[cfg(unix)]
        if self.raw_enabled {
            unsafe {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.orig);
            }
        }
        let mut out = std::io::stdout();
        let _ = out.write_all(b"\x1b[0m\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_arrows_ctrl_and_text_keys() {
        assert_eq!(decode_key(b"\x1b[A"), Some((Key::Up, 3)));
        assert_eq!(decode_key(b"\x1b[B"), Some((Key::Down, 3)));
        assert_eq!(decode_key(b"\x1b[Z"), Some((Key::BackTab, 3)));
        assert_eq!(decode_key(b"\x03"), Some((Key::Ctrl('c'), 1)));
        assert_eq!(decode_key(b"q"), Some((Key::Char('q'), 1)));
        assert_eq!(decode_key(b"\r"), Some((Key::Enter, 1)));
    }
}
