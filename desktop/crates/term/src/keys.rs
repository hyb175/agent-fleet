//! Keys to the bytes a terminal sends for them (xterm), by the `Term`'s modes.

use crate::Mode;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Key<'a> {
    /// What the key types: a character, or text from an input method.
    Text(&'a str),
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    F(u8),
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Mods {
    /// xterm's modifier parameter: 1 + shift + 2·alt + 4·ctrl.
    fn param(self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8
    }
}

/// The bytes for `key`, or None for a key with no encoding (F13+).
pub fn encode(key: Key, m: Mods, mode: Mode) -> Option<Vec<u8>> {
    let csi = |end: char, fin: &str| -> Vec<u8> {
        // `ESC [ A` (or `ESC O A` in application cursor mode), `ESC [ 1 ; m A` with modifiers.
        if m.param() > 1 {
            format!("\x1b[1;{}{end}", m.param()).into_bytes()
        } else {
            format!("{fin}{end}").into_bytes()
        }
    };
    let cursor = if mode.contains(Mode::APP_CURSOR) {
        "\x1bO"
    } else {
        "\x1b["
    };
    let tilde = |n: u8| -> Vec<u8> {
        if m.param() > 1 {
            format!("\x1b[{n};{}~", m.param()).into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };
    let alt = |b: Vec<u8>| {
        if m.alt {
            [b"\x1b".as_slice(), &b].concat()
        } else {
            b
        }
    };
    Some(match key {
        Key::Up => csi('A', cursor),
        Key::Down => csi('B', cursor),
        Key::Right => csi('C', cursor),
        Key::Left => csi('D', cursor),
        Key::Home => csi('H', cursor),
        Key::End => csi('F', cursor),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F(n @ 1..=4) => csi((b'P' + n - 1) as char, "\x1bO"),
        Key::F(n @ 5..=12) => tilde([15, 17, 18, 19, 20, 21, 23, 24][n as usize - 5]),
        Key::F(_) => return None,
        Key::Tab if m.shift => b"\x1b[Z".to_vec(),
        Key::Tab => alt(b"\t".to_vec()),
        // Shift-Enter as Alt-Enter: the newline-in-prompt chord agents read.
        Key::Enter => alt(if m.shift {
            b"\x1b\r".to_vec()
        } else {
            b"\r".to_vec()
        }),
        Key::Backspace => alt(if m.ctrl { vec![0x08] } else { vec![0x7f] }),
        Key::Escape => alt(b"\x1b".to_vec()),
        Key::Text(t) if m.ctrl => {
            let mut c = t.chars();
            let (Some(ch), None) = (c.next(), c.next()) else {
                return Some(alt(t.as_bytes().to_vec()));
            };
            let b = match ch.to_ascii_lowercase() {
                ch @ 'a'..='z' => ch as u8 & 0x1f,
                '@' | ' ' | '2' => 0,
                '[' | '3' => 0x1b,
                '\\' | '4' => 0x1c,
                ']' | '5' => 0x1d,
                '^' | '6' => 0x1e,
                '_' | '-' | '7' => 0x1f,
                '?' | '8' => 0x7f,
                _ => return Some(alt(t.as_bytes().to_vec())),
            };
            alt(vec![b])
        }
        Key::Text(t) => alt(t.as_bytes().to_vec()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(key: Key, m: Mods, mode: Mode) -> Vec<u8> {
        encode(key, m, mode).unwrap()
    }
    const N: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: false,
    };
    const C: Mods = Mods {
        ctrl: true,
        alt: false,
        shift: false,
    };
    const A: Mods = Mods {
        ctrl: false,
        alt: true,
        shift: false,
    };
    const S: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: true,
    };

    #[test]
    fn plain_and_control() {
        let m = Mode::empty();
        assert_eq!(k(Key::Text("a"), N, m), b"a");
        assert_eq!(k(Key::Text("é"), N, m), "é".as_bytes());
        assert_eq!(k(Key::Text("c"), C, m), [0x03]);
        assert_eq!(k(Key::Text("A"), C, m), [0x01]);
        assert_eq!(k(Key::Text(" "), C, m), [0x00]);
        assert_eq!(k(Key::Text("["), C, m), [0x1b]);
        assert_eq!(k(Key::Text("x"), A, m), b"\x1bx");
        assert_eq!(k(Key::Enter, N, m), b"\r");
        assert_eq!(k(Key::Enter, S, m), b"\x1b\r");
        assert_eq!(k(Key::Tab, S, m), b"\x1b[Z");
        assert_eq!(k(Key::Backspace, N, m), [0x7f]);
        assert_eq!(k(Key::Escape, N, m), b"\x1b");
    }

    #[test]
    fn cursor_keys_follow_app_cursor_mode() {
        assert_eq!(k(Key::Up, N, Mode::empty()), b"\x1b[A");
        assert_eq!(k(Key::Up, N, Mode::APP_CURSOR), b"\x1bOA");
        assert_eq!(k(Key::Left, C, Mode::APP_CURSOR), b"\x1b[1;5D");
        assert_eq!(k(Key::Home, N, Mode::empty()), b"\x1b[H");
        assert_eq!(k(Key::End, S, Mode::empty()), b"\x1b[1;2F");
    }

    #[test]
    fn tilde_and_function_keys() {
        let m = Mode::empty();
        assert_eq!(k(Key::Delete, N, m), b"\x1b[3~");
        assert_eq!(k(Key::PageUp, C, m), b"\x1b[5;5~");
        assert_eq!(k(Key::F(1), N, m), b"\x1bOP");
        assert_eq!(k(Key::F(4), S, m), b"\x1b[1;2S");
        assert_eq!(k(Key::F(5), N, m), b"\x1b[15~");
        assert_eq!(k(Key::F(12), N, m), b"\x1b[24~");
        assert!(encode(Key::F(13), N, m).is_none());
    }
}
