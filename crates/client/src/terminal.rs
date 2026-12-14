//! The embedded terminal: shells run on the server (`terminals.rs` there) and are shown and typed
//! into here, one tab per session. Output comes over each session's WebSocket into a vt100
//! screen (`terminal_core.rs`), drawn on a canvas in a grid of monospace cells.
//!
//! Sessions outlive the page: a reload lists them and reattaches, and the server replays the
//! output it kept, so the screen comes back as it was.
use std::rc::Rc;
use std::time::Duration;

use arke_protocol::{Command, Reply, TerminalEvent, TerminalInfo, TerminalInput};
use arke_ui::assets::Icon;
use arke_ui::components::IconButton;
use arke_ui::theme;
use gpui::{
    App, Bounds, ClipboardItem, Entity, EntityInputHandler, EventEmitter, FocusHandle, Hsla,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollEvent, SharedString, Size, TextRun, UTF16Selection, UnderlineStyle, Window, canvas, div,
    point, prelude::*, px, size, svg,
};
use wasm_bindgen::prelude::*;

use crate::terminal_core::{self, Emulator, Mods, Selection};
use crate::{Client, transport::Fetch};

/// Font size of the terminal's text.
const FONT_SIZE: f32 = 14.;
/// Line height, as a multiple of the font size.
const LINE_HEIGHT: f32 = 1.3;
/// Longest wait between reconnection attempts.
const MAX_RETRY: Duration = Duration::from_secs(10);

/// The panel asks the browser to hide it (Escape is the shell's, so this is the panel's button).
pub(crate) struct Hide;

/// The WebSocket of a session and the handlers that feed it to the panel.
struct Socket {
    ws: web_sys::WebSocket,
    _open: Closure<dyn FnMut(web_sys::Event)>,
    _message: Closure<dyn FnMut(web_sys::MessageEvent)>,
    _close: Closure<dyn FnMut(web_sys::CloseEvent)>,
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.ws.set_onopen(None);
        self.ws.set_onmessage(None);
        self.ws.set_onclose(None);
        let _ = self.ws.close();
    }
}

impl Socket {
    fn send_text(&self, text: &str) {
        if self.ws.ready_state() == web_sys::WebSocket::OPEN {
            let _ = self.ws.send_with_str(text);
        }
    }

    fn send_bytes(&self, bytes: &[u8]) {
        if self.ws.ready_state() == web_sys::WebSocket::OPEN {
            let _ = self.ws.send_with_u8_array(bytes);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Link {
    Connecting,
    Open,
    /// Lost; trying again.
    Retrying,
    /// The shell ended, or the server no longer has the session.
    Ended,
}

struct Session {
    info: TerminalInfo,
    emulator: Emulator,
    /// Output bytes shown so far, the position to reattach from.
    received: u64,
    /// Bytes still to drop from the next output: the server started earlier than asked.
    skip: u64,
    /// Where the replay of this connection ends; output before it is shown, not answered.
    replay_end: u64,
    socket: Option<Socket>,
    link: Link,
    retries: u32,
    /// Bumped on every connection, so a late event of an old one is ignored.
    generation: u64,
    selection: Option<Selection>,
    selecting: bool,
    /// Text an IME is composing, shown at the cursor until committed.
    marked: String,
    title: Option<String>,
    /// The size last told to the server.
    sent: (u16, u16),
}

impl Session {
    fn new(info: TerminalInfo, rows: u16, cols: u16) -> Self {
        Self {
            info,
            emulator: Emulator::new(rows, cols),
            received: 0,
            skip: 0,
            replay_end: 0,
            socket: None,
            link: Link::Connecting,
            retries: 0,
            generation: 0,
            selection: None,
            selecting: false,
            marked: String::new(),
            title: None,
            sent: (0, 0),
        }
    }

    fn send(&self, bytes: &[u8]) {
        if let Some(socket) = &self.socket {
            socket.send_bytes(bytes);
        }
    }

    fn send_size(&mut self) {
        let size = self.emulator.screen().size();
        if self.link != Link::Open || self.sent == size {
            return;
        }
        let Some(socket) = &self.socket else { return };
        let (rows, cols) = size;
        if let Ok(text) = serde_json::to_string(&TerminalInput::Resize { cols, rows }) {
            socket.send_text(&text);
            self.sent = size;
        }
    }

    fn label(&self) -> String {
        let name = self.title.clone().unwrap_or_else(|| {
            let folder = self.info.path.rsplit('/').find(|s| !s.is_empty());
            format!("{} — {}", self.info.shell, folder.unwrap_or("/"))
        });
        match (self.link, self.info.exited, self.info.exit_code) {
            (_, true, Some(code)) => format!("{name} (exited {code})"),
            (_, true, None) | (Link::Ended, ..) => format!("{name} (ended)"),
            (Link::Retrying, ..) => format!("{name} (reconnecting…)"),
            _ => name,
        }
    }
}

/// The measured grid and where it was drawn, for the mouse and the IME.
#[derive(Clone, Copy)]
struct Grid {
    origin: Point<Pixels>,
    cell: Size<Pixels>,
}

impl Grid {
    fn cell_at(&self, position: Point<Pixels>, rows: u16, cols: u16) -> (u16, u16) {
        let x = ((position.x - self.origin.x) / self.cell.width).floor();
        let y = ((position.y - self.origin.y) / self.cell.height).floor();
        let clamp = |v: f32, max: u16| {
            if v < 0. {
                0
            } else {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "non-negative and clamped to the screen"
                )]
                let v = v.min(f32::from(max.saturating_sub(1))) as u16;
                v
            }
        };
        (clamp(y, rows), clamp(x, cols))
    }
}

pub(crate) struct TerminalPanel {
    remote: Rc<Client<Fetch>>,
    sessions: Vec<Session>,
    active: usize,
    focus: FocusHandle,
    message: String,
    grid: Option<Grid>,
    /// Rows and columns that fit the panel.
    fit: (u16, u16),
    /// Part of a line scrolled by a touchpad, kept until it adds up to a line.
    scroll_rest: f32,
}

impl EventEmitter<Hide> for TerminalPanel {}

impl TerminalPanel {
    /// The panel, with the sessions the server already runs (after a reload); with none, a new
    /// shell in `path` when given.
    pub(crate) fn new(
        remote: Rc<Client<Fetch>>,
        sessions: Vec<TerminalInfo>,
        path: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut panel = Self {
            remote,
            sessions: vec![],
            active: 0,
            focus: cx.focus_handle(),
            message: String::new(),
            grid: None,
            fit: (24, 80),
            scroll_rest: 0.,
        };
        let none = sessions.is_empty();
        for info in sessions {
            panel.add(info, cx);
        }
        if none && let Some(path) = path {
            panel.open(path, cx);
        }
        panel
    }

    pub(crate) fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Lists the server's sessions, for the panel to come back after a reload.
    pub(crate) async fn list(remote: &Client<Fetch>) -> Vec<TerminalInfo> {
        match remote.execute(Command::TerminalList).await {
            Ok(Reply::Terminals(list)) => list,
            _ => vec![],
        }
    }

    /// Starts a shell in `path` (export-relative) in a new tab.
    pub(crate) fn open(&mut self, path: String, cx: &mut Context<Self>) {
        let remote = Rc::clone(&self.remote);
        let (rows, cols) = self.fit;
        self.message = "Starting a shell…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = remote
                .execute(Command::TerminalOpen { path, cols, rows })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Reply::Terminal(info)) => {
                        this.message.clear();
                        this.add(info, cx);
                        this.active = this.sessions.len() - 1;
                    }
                    Ok(_) => this.message = "Unexpected reply to opening a terminal".into(),
                    Err(error) => this.message = error.message,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn add(&mut self, info: TerminalInfo, cx: &mut Context<Self>) {
        let (rows, cols) = self.fit;
        let id = info.id;
        self.sessions.push(Session::new(info, rows, cols));
        // An ended session too: attaching replays what it printed.
        self.connect(id, cx);
    }

    fn session(&mut self, id: u64) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.info.id == id)
    }

    fn connect(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(session) = self.session(id) else {
            return;
        };
        session.generation += 1;
        session.socket = None;
        session.link = Link::Connecting;
        session.sent = (0, 0);
        let generation = session.generation;
        let since = session.received;
        match open_socket(id, since, generation, cx) {
            Ok(socket) => session.socket = Some(socket),
            Err(error) => {
                self.message = error;
                self.retry(id, cx);
            }
        }
    }

    fn opened(&mut self, id: u64, generation: u64, cx: &mut Context<Self>) {
        let Some(session) = self.session(id).filter(|s| s.generation == generation) else {
            return;
        };
        session.link = Link::Open;
        session.retries = 0;
        session.send_size();
        cx.notify();
    }

    fn event(&mut self, id: u64, generation: u64, event: TerminalEvent, cx: &mut Context<Self>) {
        let Some(session) = self.session(id).filter(|s| s.generation == generation) else {
            return;
        };
        match event {
            TerminalEvent::Attached { start, end } => {
                session.replay_end = end;
                if start > session.received {
                    // The output between is gone: start the screen over from what is kept.
                    let (rows, cols) = session.emulator.screen().size();
                    session.emulator = Emulator::new(rows, cols);
                    session.received = start;
                    session.selection = None;
                }
                session.skip = session.received - start;
            }
            TerminalEvent::Exited { code } => {
                session.info.exited = true;
                session.info.exit_code = code;
                session.link = Link::Ended;
            }
        }
        cx.notify();
    }

    fn output(&mut self, id: u64, generation: u64, bytes: &[u8], cx: &mut Context<Self>) {
        let Some(session) = self.session(id).filter(|s| s.generation == generation) else {
            return;
        };
        let skip = usize::try_from(session.skip)
            .unwrap_or(usize::MAX)
            .min(bytes.len());
        session.skip -= skip as u64;
        let bytes = &bytes[skip..];
        let replayed = session.received < session.replay_end;
        session.received += bytes.len() as u64;
        let replies = session.emulator.process(bytes);
        // Questions in a replay were asked of an earlier screen, and answered then.
        if !replies.is_empty() && !replayed {
            session.send(&replies);
        }
        let responder = session.emulator.responder();
        responder.bell = false;
        if let Some(title) = responder.title.take() {
            session.title = (!title.is_empty()).then_some(title);
        }
        if let Some(text) = responder.clipboard.take()
            && !replayed
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        cx.notify();
    }

    fn closed(&mut self, id: u64, generation: u64, cx: &mut Context<Self>) {
        let Some(session) = self.session(id).filter(|s| s.generation == generation) else {
            return;
        };
        session.socket = None;
        if session.info.exited || session.link == Link::Ended {
            session.link = Link::Ended;
            cx.notify();
            return;
        }
        self.retry(id, cx);
    }

    /// Tries the session again after a while, unless the server no longer has it.
    fn retry(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(session) = self.session(id) else {
            return;
        };
        session.link = Link::Retrying;
        let wait = Duration::from_millis(500)
            .saturating_mul(1 << session.retries.min(5))
            .min(MAX_RETRY);
        session.retries += 1;
        let remote = Rc::clone(&self.remote);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let list = remote.execute(Command::TerminalList).await;
            let _ = this.update(cx, |this, cx| {
                let Ok(Reply::Terminals(list)) = &list else {
                    // Not reachable yet: try again later.
                    this.retry(id, cx);
                    return;
                };
                let known = list.iter().find(|i| i.id == id).cloned();
                let Some(session) = this.session(id) else {
                    return;
                };
                if let Some(info) = known {
                    session.info = info;
                    this.connect(id, cx);
                } else {
                    session.link = Link::Ended;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Ends the active session's shell and closes its tab.
    fn close_active(&mut self, cx: &mut Context<Self>) {
        if self.active >= self.sessions.len() {
            return;
        }
        let session = self.sessions.remove(self.active);
        self.active = self.active.min(self.sessions.len().saturating_sub(1));
        let remote = Rc::clone(&self.remote);
        let terminal = session.info.id;
        drop(session);
        cx.spawn(async move |this, cx| {
            if let Err(error) = remote.execute(Command::TerminalClose { terminal }).await {
                let _ = this.update(cx, |this, cx| {
                    this.message = error.message;
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn active_session(&mut self) -> Option<&mut Session> {
        self.sessions.get_mut(self.active)
    }

    /// Sends what was typed, back at the bottom of the screen where it shows.
    fn type_bytes(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let Some(session) = self.active_session() else {
            return;
        };
        if session.info.exited {
            return;
        }
        session.selection = None;
        session.emulator.scroll_to_bottom();
        session.send(bytes);
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(session) = self.sessions.get(self.active) else {
            return false;
        };
        let Some(selection) = session.selection.filter(|s| !s.is_empty()) else {
            return false;
        };
        let text = selection.text(session.emulator.screen());
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        true
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let m = keystroke.modifiers;
        let key = keystroke.key.as_str();
        let mods = Mods {
            shift: m.shift,
            alt: m.alt,
            control: m.control,
            platform: m.platform,
        };
        // Ctrl+`: the browser's, to hide the panel or open another terminal.
        // Ctrl+V, Cmd+V: the browser's paste, which comes back through `paste`.
        if (m.control && key == "`") || ((m.control || m.platform) && key == "v") {
            return;
        }
        let handled = if (m.control && m.shift || m.platform) && key == "c" {
            self.copy(cx);
            true
        } else if m.control && !m.shift && !m.alt && key == "c" && self.copy(cx) {
            // With a selection Ctrl+C copies it, as in Windows Terminal; without, it interrupts.
            if let Some(session) = self.active_session() {
                session.selection = None;
            }
            cx.notify();
            true
        } else if m.shift && !m.control && !m.alt && matches!(key, "pageup" | "pagedown") {
            self.page(key == "pageup", cx)
        } else if typed_by_layout(keystroke) {
            // AltGr and Option characters: text, which the input handler gets.
            false
        } else {
            let app_cursor = self
                .sessions
                .get(self.active)
                .is_some_and(|s| s.emulator.screen().application_cursor());
            match terminal_core::encode_key(key, mods, app_cursor) {
                Some(bytes) => {
                    self.type_bytes(&bytes, cx);
                    true
                }
                None => false,
            }
        };
        if handled {
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    /// Shift+PageUp/PageDown: scrolls back through the output, on the normal screen.
    fn page(&mut self, up: bool, cx: &mut Context<Self>) -> bool {
        let Some(session) = self.active_session() else {
            return false;
        };
        if session.emulator.screen().alternate_screen() {
            return false;
        }
        let rows = isize::try_from(session.emulator.screen().size().0.saturating_sub(1).max(1))
            .unwrap_or(1);
        session.emulator.scroll(if up { rows } else { -rows });
        cx.notify();
        true
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(grid) = self.grid else { return };
        let delta = event.delta.pixel_delta(grid.cell.height).y / grid.cell.height;
        self.scroll_rest += delta;
        let lines = self.scroll_rest.trunc();
        if lines == 0. {
            return;
        }
        self.scroll_rest -= lines;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "whole lines of one scroll event"
        )]
        let lines = lines as isize;
        let Some(session) = self.active_session() else {
            return;
        };
        let screen = session.emulator.screen();
        if screen.alternate_screen() {
            // Full-screen programs (less, vim, htop...) scroll with the arrow keys.
            let key = if lines > 0 { "up" } else { "down" };
            let app_cursor = screen.application_cursor();
            if let Some(bytes) = terminal_core::encode_key(key, Mods::default(), app_cursor) {
                let bytes = bytes.repeat(lines.unsigned_abs().min(20));
                session.send(&bytes);
            }
        } else {
            session.emulator.scroll(lines);
        }
        cx.notify();
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(grid) = self.grid else { return };
        let Some(session) = self.active_session() else {
            return;
        };
        let (rows, cols) = session.emulator.screen().size();
        let cell = grid.cell_at(event.position, rows, cols);
        session.selection = Some(Selection {
            anchor: cell,
            head: cell,
        });
        session.selecting = true;
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(grid) = self.grid else { return };
        let Some(session) = self.active_session() else {
            return;
        };
        if !session.selecting {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            session.selecting = false;
            return;
        }
        let (rows, cols) = session.emulator.screen().size();
        if let Some(selection) = &mut session.selection {
            let head = grid.cell_at(event.position, rows, cols);
            if selection.head != head {
                selection.head = head;
                cx.notify();
            }
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(session) = self.active_session() else {
            return;
        };
        session.selecting = false;
        if session.selection.is_some_and(Selection::is_empty) {
            session.selection = None;
        }
        cx.notify();
    }

    /// The grid fits the panel: resizes the screens and tells the server.
    fn fit_to(&mut self, bounds: Bounds<Pixels>, cell: Size<Pixels>, cx: &mut Context<Self>) {
        self.grid = Some(Grid {
            origin: bounds.origin,
            cell,
        });
        let count = |length: Pixels, cell: Pixels, max: u16| {
            let n = (length / cell).floor().max(1.);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "at least 1 and clamped to the protocol's maximum"
            )]
            let n = n.min(f32::from(max)) as u16;
            n
        };
        let fit = (
            count(
                bounds.size.height,
                cell.height,
                arke_protocol::TERMINAL_MAX_ROWS,
            ),
            count(
                bounds.size.width,
                cell.width,
                arke_protocol::TERMINAL_MAX_COLUMNS,
            ),
        );
        self.fit = fit;
        let mut changed = false;
        for session in &mut self.sessions {
            if session.emulator.resize(fit.0, fit.1) {
                session.selection = None;
                changed = true;
            }
            session.send_size();
        }
        if changed {
            cx.notify();
        }
    }

    fn tab_strip(&self, cx: &mut Context<Self>) -> gpui::Div {
        let tabs = self.sessions.iter().enumerate().map(|(index, session)| {
            let active = index == self.active;
            div()
                .id(("terminal-tab", index))
                .h(theme::h_ctl())
                .max_w(px(280.))
                .flex()
                .items_center()
                .gap(theme::s_6())
                .px(theme::s_8())
                .rounded(theme::r_4())
                .when(active, |tab| {
                    tab.bg(theme::wash_strong()).text_color(theme::text())
                })
                .when(!active, |tab| tab.hover(|tab| tab.bg(theme::wash())))
                .cursor_pointer()
                .child(
                    svg()
                        .flex_none()
                        .size(theme::icon_sm())
                        .path(Icon::Terminal.path())
                        .text_color(theme::text_muted()),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(session.label()),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.active = index;
                    window.focus(&this.focus, cx);
                    cx.notify();
                }))
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_4())
            .h(theme::h_bar())
            .px(theme::s_8())
            .border_b_1()
            .border_color(theme::line())
            .text_size(theme::fs_13())
            .text_color(theme::text_muted())
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .flex_shrink(1.)
                    .gap(theme::s_4())
                    .overflow_hidden()
                    .children(tabs),
            )
            .child(
                IconButton::new("terminal-new", Icon::Plus, "New terminal").on_click(cx.listener(
                    |this, _, _, cx| {
                        let path = this
                            .sessions
                            .get(this.active)
                            .map_or_else(|| "/".into(), |s| s.info.path.clone());
                        this.open(path, cx);
                    },
                )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(self.message.clone()),
            )
            .when(!self.sessions.is_empty(), |strip| {
                strip.child(
                    IconButton::new("terminal-close", Icon::Trash, "Close terminal")
                        .on_click(cx.listener(|this, _, _, cx| this.close_active(cx))),
                )
            })
            .child(
                IconButton::new("terminal-hide", Icon::Close, "Hide (Ctrl+`)")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Hide))),
            )
    }
}

/// Whether the keyboard layout made a character of this key with Alt (AltGr, or macOS's
/// Option): it is text, not Meta.
fn typed_by_layout(keystroke: &gpui::Keystroke) -> bool {
    let m = keystroke.modifiers;
    m.alt
        && !m.platform
        && keystroke.key_char.as_deref().is_some_and(|c| {
            !c.is_empty()
                && !c.eq_ignore_ascii_case(&keystroke.key)
                && !c.chars().all(char::is_control)
        })
}

/// Opens a session's WebSocket on this page's origin, feeding its events to the panel.
fn open_socket(
    id: u64,
    since: u64,
    generation: u64,
    cx: &mut Context<TerminalPanel>,
) -> Result<Socket, String> {
    let location = web_sys::window()
        .ok_or("A browser window is required")?
        .location();
    let scheme = match location.protocol().as_deref() {
        Ok("https:") => "wss:",
        _ => "ws:",
    };
    let host = location.host().map_err(|_unreadable| "No page host")?;
    let url = format!("{scheme}//{host}/api/terminal/{id}?since={since}");
    let ws = web_sys::WebSocket::new(&url).map_err(|e| {
        e.as_string()
            .unwrap_or_else(|| "Could not open the terminal's connection".into())
    })?;
    ws.set_binary_type(web_sys::BinaryType::Arraybuffer);

    let weak = cx.weak_entity();
    let mut async_cx = cx.to_async();
    let open = Closure::new(move |_: web_sys::Event| {
        let _ = weak.update(&mut async_cx, |this: &mut TerminalPanel, cx| {
            this.opened(id, generation, cx);
        });
    });
    let weak = cx.weak_entity();
    let mut async_cx = cx.to_async();
    let message = Closure::new(move |event: web_sys::MessageEvent| {
        let data = event.data();
        if let Some(text) = data.as_string() {
            if let Ok(event) = serde_json::from_str::<TerminalEvent>(&text) {
                let _ = weak.update(&mut async_cx, |this: &mut TerminalPanel, cx| {
                    this.event(id, generation, event, cx);
                });
            }
        } else if let Some(buffer) = data.dyn_ref::<js_sys::ArrayBuffer>() {
            let bytes = js_sys::Uint8Array::new(buffer).to_vec();
            let _ = weak.update(&mut async_cx, |this: &mut TerminalPanel, cx| {
                this.output(id, generation, &bytes, cx);
            });
        }
    });
    let weak = cx.weak_entity();
    let mut async_cx = cx.to_async();
    let close = Closure::new(move |_: web_sys::CloseEvent| {
        let _ = weak.update(&mut async_cx, |this: &mut TerminalPanel, cx| {
            this.closed(id, generation, cx);
        });
    });
    ws.set_onopen(Some(open.as_ref().unchecked_ref()));
    ws.set_onmessage(Some(message.as_ref().unchecked_ref()));
    ws.set_onclose(Some(close.as_ref().unchecked_ref()));
    Ok(Socket {
        ws,
        _open: open,
        _message: message,
        _close: close,
    })
}

fn color((r, g, b): terminal_core::Rgb) -> Hsla {
    gpui::rgb(u32::from_be_bytes([0, r, g, b])).into()
}

fn rgb_of(color: gpui::Rgba) -> terminal_core::Rgb {
    let channel = |v: f32| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a 0–1 channel scaled to a byte"
        )]
        let v = (v.clamp(0., 1.) * 255.).round() as u8;
        v
    };
    (channel(color.r), channel(color.g), channel(color.b))
}

/// What a cell looks like: colors and decorations, for grouping cells into runs.
#[derive(Clone, Copy, PartialEq)]
struct Look {
    fg: Hsla,
    bg: Option<Hsla>,
    underline: bool,
}

fn look(cell: &vt100::Cell, selected: bool, dark: bool) -> Look {
    let text = rgb_of(theme::text());
    let paper = rgb_of(theme::paper());
    // Bold shows as the bright color, as terminals traditionally do (one weight is loaded).
    let fg_color = match cell.fgcolor() {
        vt100::Color::Idx(i) if i < 8 && cell.bold() => vt100::Color::Idx(i + 8),
        other => other,
    };
    let mut fg = terminal_core::rgb(fg_color, text, dark);
    let mut bg = terminal_core::rgb(cell.bgcolor(), paper, dark);
    let mut has_bg = cell.bgcolor() != vt100::Color::Default;
    if cell.inverse() {
        std::mem::swap(&mut fg, &mut bg);
        has_bg = true;
    }
    let mut fg = color(fg);
    if cell.dim() {
        fg.a *= 0.6;
    }
    let bg = if selected {
        Some(theme::selection().into())
    } else {
        has_bg.then(|| color(bg))
    };
    Look {
        fg,
        bg,
        underline: cell.underline(),
    }
}

/// A piece of text to draw: where, what, how, and the width each glyph is forced to.
type Text = (Point<Pixels>, String, Look, Option<Pixels>);

/// What to draw of a screen, worked out while the panel is read.
struct Painting {
    backgrounds: Vec<(Bounds<Pixels>, Hsla)>,
    texts: Vec<Text>,
    cursor: Option<Bounds<Pixels>>,
    /// IME composition at the cursor.
    marked: Option<(Point<Pixels>, String)>,
}

/// Lays out a session's screen. Narrow cells of one look are shaped together with every glyph
/// forced into its cell; wide (CJK) characters are drawn one by one over two cells.
fn layout_screen(session: &Session, bounds: Bounds<Pixels>, cell: Size<Pixels>) -> Painting {
    let screen = session.emulator.screen();
    let dark = theme::is_dark();
    let (rows, cols) = screen.size();
    let selection = session.selection;
    let cell_origin = |row: u16, col: u16| {
        point(
            bounds.origin.x + cell.width * f32::from(col),
            bounds.origin.y + cell.height * f32::from(row),
        )
    };
    let mut backgrounds = vec![];
    let mut texts: Vec<Text> = vec![];
    for row in 0..rows {
        let mut run: Option<(u16, String, Look)> = None;
        let flush = |run: &mut Option<(u16, String, Look)>, texts: &mut Vec<Text>| {
            if let Some((start, text, look)) = run.take()
                && !text.trim().is_empty()
            {
                texts.push((cell_origin(row, start), text, look, Some(cell.width)));
            }
        };
        let mut col = 0;
        while col < cols {
            let Some(c) = screen.cell(row, col) else {
                break;
            };
            if c.is_wide_continuation() {
                col += 1;
                continue;
            }
            let selected = selection.is_some_and(|s| s.contains(row, col));
            let look = look(c, selected, dark);
            let width = if c.is_wide() { 2 } else { 1 };
            if let Some(bg) = look.bg {
                let origin = cell_origin(row, col);
                let area = size(cell.width * f32::from(width), cell.height);
                backgrounds.push((Bounds::new(origin, area), bg));
            }
            let contents = c.contents();
            let text = if contents.is_empty() { " " } else { contents };
            if c.is_wide() {
                flush(&mut run, &mut texts);
                texts.push((cell_origin(row, col), text.to_owned(), look, None));
            } else {
                match &mut run {
                    Some((_, run_text, run_look)) if *run_look == look => run_text.push_str(text),
                    _ => {
                        flush(&mut run, &mut texts);
                        run = Some((col, text.to_owned(), look));
                    }
                }
            }
            col += width;
        }
        flush(&mut run, &mut texts);
    }
    // The cursor; only at the bottom, where typing shows.
    let (cursor_row, cursor_col) = screen.cursor_position();
    let at_cursor = cell_origin(cursor_row, cursor_col);
    let show_cursor = !screen.hide_cursor() && screen.scrollback() == 0 && !session.info.exited;
    Painting {
        backgrounds,
        texts,
        cursor: show_cursor.then(|| Bounds::new(at_cursor, cell)),
        marked: (!session.marked.is_empty()).then(|| (at_cursor, session.marked.clone())),
    }
}

fn text_run(len: usize, color: Hsla, background: Option<Hsla>, underline: bool) -> TextRun {
    TextRun {
        len,
        font: gpui::font(theme::mono_font()),
        color,
        background_color: background,
        underline: underline.then_some(UnderlineStyle {
            thickness: px(1.),
            color: Some(color),
            wavy: false,
        }),
        strikethrough: None,
    }
}

/// Draws the active session's screen.
fn paint_screen(
    panel: &Entity<TerminalPanel>,
    bounds: Bounds<Pixels>,
    cell: Size<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let panel = panel.read(cx);
    let focused = panel.focus.is_focused(window);
    let Some(painting) = panel
        .sessions
        .get(panel.active)
        .map(|session| layout_screen(session, bounds, cell))
    else {
        return;
    };
    for (area, color) in painting.backgrounds {
        window.paint_quad(gpui::fill(area, color));
    }
    let cursor_color: Hsla = theme::text().into();
    if let Some(cursor) = painting.cursor {
        if focused {
            window.paint_quad(gpui::fill(cursor, cursor_color.opacity(0.35)));
        } else {
            window.paint_quad(gpui::outline(
                cursor,
                cursor_color,
                gpui::BorderStyle::Solid,
            ));
        }
    }
    let font_size = px(FONT_SIZE);
    let text_system = Rc::clone(window.text_system());
    for (origin, text, look, force) in painting.texts {
        let run = text_run(text.len(), look.fg, None, look.underline);
        let line = text_system.shape_line(SharedString::from(text), font_size, &[run], force);
        let _ = line.paint(origin, cell.height, gpui::TextAlign::Left, None, window, cx);
    }
    // Text an IME is composing, underlined at the cursor.
    if let Some((origin, marked)) = painting.marked {
        let run = text_run(
            marked.len(),
            cursor_color,
            Some(theme::paper().into()),
            true,
        );
        let line = text_system.shape_line(SharedString::from(marked), font_size, &[run], None);
        let _ = line.paint(origin, cell.height, gpui::TextAlign::Left, None, window, cx);
    }
}

/// The size of one cell of the monospace font.
fn cell_size(window: &Window) -> Size<Pixels> {
    let text_system = window.text_system();
    let font_id = text_system.resolve_font(&gpui::font(theme::mono_font()));
    let width = text_system
        .advance(font_id, px(FONT_SIZE), 'm')
        .map_or(px(FONT_SIZE * 0.6), |advance| advance.width);
    size(width, px((FONT_SIZE * LINE_HEIGHT).round()))
}

impl Render for TerminalPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let screen = canvas(
            {
                let entity = entity.clone();
                move |bounds, window, cx| {
                    let cell = cell_size(window);
                    entity.update(cx, |panel, cx| panel.fit_to(bounds, cell, cx));
                    cell
                }
            },
            move |bounds, cell, window, cx| {
                let focus = entity.read(cx).focus.clone();
                window.handle_input(
                    &focus,
                    gpui::ElementInputHandler::new(bounds, entity.clone()),
                    cx,
                );
                paint_screen(&entity, bounds, cell, window, cx);
            },
        )
        .size_full();
        div()
            .flex()
            .flex_col()
            .h(px(320.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(theme::line())
            .bg(theme::paper())
            .child(self.tab_strip(cx))
            .child(
                div()
                    .id("terminal-screen")
                    .flex_1()
                    .min_h_0()
                    .px(theme::s_12())
                    .py(theme::s_6())
                    .overflow_hidden()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::key_down))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                    .on_mouse_move(cx.listener(|this, event, _, cx| this.mouse_move(event, cx)))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, event, _, cx| this.mouse_up(event, cx)),
                    )
                    .on_scroll(cx.listener(|this, event, _, cx| this.scroll(event, cx)))
                    .when(self.sessions.is_empty(), |view| {
                        view.child(
                            div()
                                .p_2()
                                .text_color(theme::text_muted())
                                .child("No terminal. + starts a shell in this folder."),
                        )
                    })
                    .when(!self.sessions.is_empty(), |view| view.child(screen)),
            )
    }
}

impl EntityInputHandler for TerminalPanel {
    fn text_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        adjusted_range: &mut Option<std::ops::Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let marked = &self.sessions.get(self.active)?.marked;
        let utf16: Vec<u16> = marked.encode_utf16().collect();
        let end = range.end.min(utf16.len());
        let start = range.start.min(end);
        adjusted_range.replace(start..end);
        Some(String::from_utf16_lossy(&utf16[start..end]))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self
            .sessions
            .get(self.active)?
            .marked
            .encode_utf16()
            .count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        let marked = &self.sessions.get(self.active)?.marked;
        (!marked.is_empty()).then(|| 0..marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.active_session() {
            session.marked.clear();
        }
        cx.notify();
    }

    fn paste(&mut self, item: ClipboardItem, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = item.text() else { return };
        let bracketed = self
            .sessions
            .get(self.active)
            .is_some_and(|s| s.emulator.screen().bracketed_paste());
        self.type_bytes(&terminal_core::encode_paste(&text, bracketed), cx);
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<std::ops::Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = self.active_session() {
            session.marked.clear();
        }
        if !text.is_empty() {
            self.type_bytes(text.replace('\n', "\r").as_bytes(), cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<std::ops::Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<std::ops::Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = self.active_session() {
            new_text.clone_into(&mut session.marked);
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: std::ops::Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let cell = self.grid?.cell;
        let (row, col) = self
            .sessions
            .get(self.active)?
            .emulator
            .screen()
            .cursor_position();
        Some(Bounds::new(
            point(
                element_bounds.origin.x + cell.width * f32::from(col),
                element_bounds.origin.y + cell.height * f32::from(row),
            ),
            cell,
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
