//! The embedded terminal's emulation, independent of the browser: the screen (vt100), what keys
//! and pastes send to the shell (xterm's encodings), the answers to the shell's queries, and
//! selections. The GPUI panel (`terminal.rs`) draws and drives it.

/// Lines kept above the screen for scrolling back.
pub const SCROLLBACK: usize = 5000;

/// Modifier keys held with a key.
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per modifier key, as the keyboard has them"
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    /// Shift.
    pub shift: bool,
    /// Alt (Option).
    pub alt: bool,
    /// Control.
    pub control: bool,
    /// Command (macOS) or the Windows key.
    pub platform: bool,
}

impl Mods {
    /// xterm's modifier parameter: 1 plus Shift 1, Alt 2, Control 4.
    fn param(self) -> u8 {
        1 + u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.control)
    }

    fn any(self) -> bool {
        self.shift || self.alt || self.control
    }
}

/// What the screen asks for besides drawing: answers to the shell's queries, a title, text for
/// the clipboard (OSC 52).
#[derive(Default)]
pub struct Responder {
    /// Bytes to send back to the shell.
    pub replies: Vec<u8>,
    /// The window title the shell set.
    pub title: Option<String>,
    /// Text the shell asked to put on the clipboard.
    pub clipboard: Option<String>,
    /// The bell rang.
    pub bell: bool,
}

impl vt100::Callbacks for Responder {
    fn audible_bell(&mut self, _: &mut vt100::Screen) {
        self.bell = true;
    }

    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = Some(String::from_utf8_lossy(title).chars().take(200).collect());
    }

    fn copy_to_clipboard(&mut self, _: &mut vt100::Screen, _ty: &[u8], data: &[u8]) {
        if let Some(text) = decode_base64(data).and_then(|bytes| String::from_utf8(bytes).ok()) {
            self.clipboard = Some(text);
        }
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let first = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        match (i1, c, first) {
            // Device status: fine.
            (None, 'n', 5) => self.replies.extend_from_slice(b"\x1b[0n"),
            // Where the cursor is, from 1.
            (None, 'n', 6) => {
                let (row, col) = screen.cursor_position();
                self.replies
                    .extend(format!("\x1b[{};{}R", row + 1, col + 1).bytes());
            }
            // Primary device attributes: a VT220 with ANSI colors.
            (None, 'c', 0) => self.replies.extend_from_slice(b"\x1b[?62;22c"),
            // Secondary device attributes.
            (Some(b'>'), 'c', 0) => self.replies.extend_from_slice(b"\x1b[>0;0;0c"),
            _ => {}
        }
    }
}

/// Standard base64, as OSC 52 carries text; `None` when it isn't.
fn decode_base64(data: &[u8]) -> Option<Vec<u8>> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let data: Vec<u8> = data.iter().copied().filter(|&c| c != b'=').collect();
    let mut out = Vec::with_capacity(data.len() * 3 / 4);
    for chunk in data.chunks(4) {
        let mut bits = 0_u32;
        for (i, &c) in chunk.iter().enumerate() {
            bits |= u32::from(value(c)?) << (18 - 6 * i);
        }
        let bytes = bits.to_be_bytes();
        out.extend_from_slice(&bytes[1..chunk.len()]);
    }
    Some(out)
}

/// A terminal's screen and what it asks of the shell.
pub struct Emulator {
    parser: vt100::Parser<Responder>,
}

impl Emulator {
    /// An empty screen of `rows` × `cols`.
    pub fn new(rows: u16, cols: u16) -> Self {
        Self {
            parser: vt100::Parser::new_with_callbacks(
                rows.max(1),
                cols.max(1),
                SCROLLBACK,
                Responder::default(),
            ),
        }
    }

    /// Shows the shell's output; the bytes to send back, when it asked something.
    pub fn process(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.parser.process(bytes);
        std::mem::take(&mut self.parser.callbacks_mut().replies)
    }

    /// The screen as shown.
    pub fn screen(&self) -> &vt100::Screen {
        self.parser.screen()
    }

    /// The title, clipboard text and bell the shell asked for since last looked at.
    pub fn responder(&mut self) -> &mut Responder {
        self.parser.callbacks_mut()
    }

    /// Changes the screen's size; whether it changed.
    pub fn resize(&mut self, rows: u16, cols: u16) -> bool {
        let (rows, cols) = (rows.max(1), cols.max(1));
        if self.parser.screen().size() == (rows, cols) {
            return false;
        }
        self.parser.screen_mut().set_size(rows, cols);
        true
    }

    /// Lines scrolled back from the bottom.
    pub fn scrollback(&self) -> usize {
        self.parser.screen().scrollback()
    }

    /// Scrolls back (positive) or forward (negative) by `lines`, within what is kept.
    pub fn scroll(&mut self, lines: isize) {
        let now = self.scrollback();
        self.parser
            .screen_mut()
            .set_scrollback(now.saturating_add_signed(lines));
    }

    /// Back to the bottom, where typing shows.
    pub fn scroll_to_bottom(&mut self) {
        self.parser.screen_mut().set_scrollback(0);
    }
}

/// What a key sends to the shell; `None` for keys that type text, which arrive as text input
/// (so IMEs and keyboard layouts work), and keys the terminal leaves alone.
pub fn encode_key(key: &str, mods: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    let esc = |rest: &str| {
        let mut bytes = vec![0x1b];
        bytes.extend_from_slice(rest.as_bytes());
        bytes
    };
    // Cursor keys: `ESC [ A`, `ESC O A` in application mode, `ESC [ 1 ; m A` with modifiers.
    let cursor = |c: char| {
        Some(if mods.any() {
            esc(&format!("[1;{}{c}", mods.param()))
        } else if app_cursor {
            esc(&format!("O{c}"))
        } else {
            esc(&format!("[{c}"))
        })
    };
    let tilde = |n: u8| {
        Some(if mods.any() {
            esc(&format!("[{n};{}~", mods.param()))
        } else {
            esc(&format!("[{n}~"))
        })
    };
    let function = |c: char| {
        Some(if mods.any() {
            esc(&format!("[1;{}{c}", mods.param()))
        } else {
            esc(&format!("O{c}"))
        })
    };
    let alt = |bytes: &[u8]| {
        let mut out = Vec::with_capacity(bytes.len() + 1);
        if mods.alt {
            out.push(0x1b);
        }
        out.extend_from_slice(bytes);
        Some(out)
    };
    if mods.platform {
        return None;
    }
    match key {
        "up" => cursor('A'),
        "down" => cursor('B'),
        "right" => cursor('C'),
        "left" => cursor('D'),
        "home" => cursor('H'),
        "end" => cursor('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => function('P'),
        "f2" => function('Q'),
        "f3" => function('R'),
        "f4" => function('S'),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        "enter" => alt(b"\r"),
        "escape" => alt(b"\x1b"),
        "tab" if mods.shift => Some(esc("[Z")),
        "tab" => alt(b"\t"),
        "backspace" if mods.control => alt(b"\x08"),
        "backspace" => alt(b"\x7f"),
        "space" if mods.control => alt(b"\0"),
        _ if mods.control => {
            let mut chars = key.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return None;
            };
            alt(&[control_byte(c)?])
        }
        // Alt with a character: Meta, as ESC before it.
        _ if mods.alt => {
            let mut chars = key.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return None;
            };
            let c = if mods.shift {
                c.to_ascii_uppercase()
            } else {
                c
            };
            alt(c.to_string().as_bytes())
        }
        _ => None,
    }
}

/// The control character Ctrl makes of a key, as xterm does.
fn control_byte(c: char) -> Option<u8> {
    Some(match c.to_ascii_lowercase() {
        c @ 'a'..='z' => c as u8 - b'a' + 1,
        '@' | '2' | ' ' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '-' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

/// What a paste sends: line breaks as Enter (`\r`), and with bracketed paste on, the markers
/// around it (and any marker inside taken out, so pasted text can't end the paste early).
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        let inner = text.replace("\x1b[201~", "").replace("\x1b[200~", "");
        format!("\x1b[200~{inner}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

/// A selection on the screen as shown, from the cell where it started to where it is now
/// (either may come first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    /// Row and column where the drag started.
    pub anchor: (u16, u16),
    /// Row and column under the pointer now.
    pub head: (u16, u16),
}

impl Selection {
    /// Start and end, in reading order; the end is the last cell selected.
    pub fn ordered(self) -> ((u16, u16), (u16, u16)) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    /// Whether the cell is selected.
    pub fn contains(self, row: u16, col: u16) -> bool {
        let (start, end) = self.ordered();
        (row, col) >= start && (row, col) <= end
    }

    /// Whether nothing is selected beyond the cell clicked.
    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }

    /// The selected text, lines joined by `\n`, trailing blanks of each line left out.
    pub fn text(self, screen: &vt100::Screen) -> String {
        let (start, end) = self.ordered();
        let text = screen.contents_between(start.0, start.1, end.0, end.1.saturating_add(1));
        text.lines()
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// An RGB color.
pub type Rgb = (u8, u8, u8);

/// The 16 ANSI colors on a light background and on a dark one.
const PALETTE_LIGHT: [Rgb; 16] = [
    (0x00, 0x00, 0x00),
    (0xc4, 0x1a, 0x16),
    (0x00, 0x7a, 0x1f),
    (0x8a, 0x6a, 0x00),
    (0x1f, 0x4f, 0xd1),
    (0x9b, 0x2b, 0xb0),
    (0x00, 0x7a, 0x8a),
    (0xa0, 0xa0, 0xa0),
    (0x5c, 0x5c, 0x5c),
    (0xe0, 0x3a, 0x30),
    (0x1f, 0x9e, 0x3a),
    (0xb0, 0x8a, 0x00),
    (0x3d, 0x6f, 0xf0),
    (0xc0, 0x4d, 0xd6),
    (0x00, 0x9a, 0xad),
    (0x30, 0x30, 0x30),
];
const PALETTE_DARK: [Rgb; 16] = [
    (0x1e, 0x1e, 0x1e),
    (0xf1, 0x4c, 0x4c),
    (0x23, 0xd1, 0x8b),
    (0xf5, 0xf5, 0x43),
    (0x3b, 0x8e, 0xea),
    (0xd6, 0x70, 0xd6),
    (0x29, 0xb8, 0xdb),
    (0xcc, 0xcc, 0xcc),
    (0x66, 0x66, 0x66),
    (0xf1, 0x4c, 0x4c),
    (0x23, 0xd1, 0x8b),
    (0xf5, 0xf5, 0x43),
    (0x3b, 0x8e, 0xea),
    (0xd6, 0x70, 0xd6),
    (0x29, 0xb8, 0xdb),
    (0xf0, 0xf0, 0xf0),
];

/// A cell color as RGB: `default` for the default color, the 256-color palette otherwise.
pub fn rgb(color: vt100::Color, default: Rgb, dark: bool) -> Rgb {
    match color {
        vt100::Color::Default => default,
        vt100::Color::Rgb(r, g, b) => (r, g, b),
        vt100::Color::Idx(i) if i < 16 => {
            if dark {
                PALETTE_DARK[usize::from(i)]
            } else {
                PALETTE_LIGHT[usize::from(i)]
            }
        }
        vt100::Color::Idx(i) if i < 232 => {
            let i = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            (level(i / 36), level(i / 6 % 6), level(i % 6))
        }
        vt100::Color::Idx(i) => {
            let v = 8 + (i - 232) * 10;
            (v, v, v)
        }
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "a failing test should stop right there")]
mod tests {
    use super::*;

    fn key(key: &str, mods: Mods) -> Option<Vec<u8>> {
        encode_key(key, mods, false)
    }

    const CTRL: Mods = Mods {
        shift: false,
        alt: false,
        control: true,
        platform: false,
    };
    const ALT: Mods = Mods {
        shift: false,
        alt: true,
        control: false,
        platform: false,
    };
    const SHIFT: Mods = Mods {
        shift: true,
        alt: false,
        control: false,
        platform: false,
    };

    #[test]
    fn keys_send_what_xterm_sends() {
        let none = Mods::default();
        assert_eq!(key("enter", none).unwrap(), b"\r");
        assert_eq!(key("backspace", none).unwrap(), b"\x7f");
        assert_eq!(key("tab", none).unwrap(), b"\t");
        assert_eq!(key("tab", SHIFT).unwrap(), b"\x1b[Z");
        assert_eq!(key("escape", none).unwrap(), b"\x1b");
        assert_eq!(key("up", none).unwrap(), b"\x1b[A");
        assert_eq!(encode_key("up", none, true).unwrap(), b"\x1bOA");
        assert_eq!(key("right", CTRL).unwrap(), b"\x1b[1;5C");
        assert_eq!(key("left", ALT).unwrap(), b"\x1b[1;3D");
        assert_eq!(key("delete", none).unwrap(), b"\x1b[3~");
        assert_eq!(key("pageup", SHIFT).unwrap(), b"\x1b[5;2~");
        assert_eq!(key("f1", none).unwrap(), b"\x1bOP");
        assert_eq!(key("f5", none).unwrap(), b"\x1b[15~");
        assert_eq!(key("f12", CTRL).unwrap(), b"\x1b[24;5~");
    }

    #[test]
    fn control_and_alt_make_control_characters_and_meta() {
        assert_eq!(key("c", CTRL).unwrap(), [0x03]);
        assert_eq!(key("d", CTRL).unwrap(), [0x04]);
        assert_eq!(key("C", CTRL).unwrap(), [0x03]);
        assert_eq!(key("[", CTRL).unwrap(), [0x1b]);
        assert_eq!(key("space", CTRL).unwrap(), [0]);
        assert_eq!(key("b", ALT).unwrap(), b"\x1bb");
        assert_eq!(key("enter", ALT).unwrap(), b"\x1b\r");
        // Characters typed alone come as text input instead.
        assert_eq!(key("a", Mods::default()), None);
        assert_eq!(key("a", SHIFT), None);
        // Command shortcuts are the browser's and Arke's.
        let platform = Mods {
            platform: true,
            ..Mods::default()
        };
        assert_eq!(key("c", platform), None);
    }

    #[test]
    fn pastes_send_enter_and_are_bracketed_when_asked() {
        assert_eq!(encode_paste("a\nb\r\nc", false), b"a\rb\rc");
        assert_eq!(encode_paste("ls", true), b"\x1b[200~ls\x1b[201~");
        // A paste can't close its brackets early and run what follows.
        assert_eq!(
            encode_paste("x\x1b[201~rm -rf ~\n", true),
            b"\x1b[200~xrm -rf ~\r\x1b[201~"
        );
    }

    #[test]
    fn the_screen_answers_the_shells_queries() {
        let mut term = Emulator::new(24, 80);
        assert_eq!(term.process(b"abc\x1b[6n"), b"\x1b[1;4R");
        assert_eq!(term.process(b"\x1b[c"), b"\x1b[?62;22c");
        assert_eq!(term.process(b"\x1b[5n"), b"\x1b[0n");
        assert!(term.process(b"plain output").is_empty());
        term.process(b"\x1b]2;my title\x07");
        assert_eq!(term.responder().title.as_deref(), Some("my title"));
        // OSC 52: "hello" in base64.
        term.process(b"\x1b]52;c;aGVsbG8=\x07");
        assert_eq!(term.responder().clipboard.as_deref(), Some("hello"));
    }

    #[test]
    fn selections_copy_what_is_shown() {
        let mut term = Emulator::new(5, 20);
        term.process(b"first line   \r\nsecond line\r\n");
        let selection = Selection {
            anchor: (1, 5),
            head: (0, 6),
        };
        assert_eq!(selection.text(term.screen()), "line\nsecond");
        assert!(selection.contains(0, 10));
        assert!(!selection.contains(1, 6));
        assert!(
            Selection {
                anchor: (2, 2),
                head: (2, 2)
            }
            .is_empty()
        );
    }

    #[test]
    fn resizing_and_scrolling_back() {
        let mut term = Emulator::new(3, 10);
        assert!(!term.resize(3, 10));
        assert!(term.resize(4, 12));
        assert_eq!(term.screen().size(), (4, 12));
        for i in 0..20 {
            term.process(format!("line {i}\r\n").as_bytes());
        }
        term.scroll(5);
        assert_eq!(term.scrollback(), 5);
        term.scroll(-100);
        assert_eq!(term.scrollback(), 0);
        term.scroll(100_000);
        assert!(term.scrollback() <= SCROLLBACK);
    }

    #[test]
    fn colors_follow_xterms_palette() {
        let default = (1, 2, 3);
        assert_eq!(rgb(vt100::Color::Default, default, false), default);
        assert_eq!(rgb(vt100::Color::Rgb(9, 8, 7), default, true), (9, 8, 7));
        assert_eq!(rgb(vt100::Color::Idx(16), default, true), (0, 0, 0));
        assert_eq!(rgb(vt100::Color::Idx(231), default, true), (255, 255, 255));
        assert_eq!(rgb(vt100::Color::Idx(232), default, true), (8, 8, 8));
        assert_ne!(
            rgb(vt100::Color::Idx(1), default, true),
            rgb(vt100::Color::Idx(1), default, false)
        );
    }

    #[test]
    fn base64_decodes_and_refuses_garbage() {
        assert_eq!(decode_base64(b"aGk=").unwrap(), b"hi");
        assert_eq!(decode_base64(b"aGVsbG8gd29ybGQ=").unwrap(), b"hello world");
        assert_eq!(decode_base64(b"!!"), None);
    }
}
