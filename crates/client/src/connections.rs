//! The connection manager uses the original hub's credential and host-key decisions.
use crate::{Client, transport::Fetch};
use arke_protocol::{Command, Connect, Connection, HostKeyChallenge, RemoteCommand, Reply};
use arke_ui::{
    components::Button,
    text_input::{InputEvent, TextInput},
    theme,
};
use gpui::{Entity, EventEmitter, Subscription, Window, div, prelude::*};
use std::rc::Rc;

/// A validated saved location was opened.
pub(crate) struct Opened(pub Connection);
pub(crate) struct ConnectionPanel {
    remote: Rc<Client<Fetch>>,
    label: Entity<TextInput>,
    url: Entity<TextInput>,
    username: Entity<TextInput>,
    password: Entity<TextInput>,
    allow_http: bool,
    remember: bool,
    busy: bool,
    entries: Vec<Connection>,
    pending: Option<HostKeyChallenge>,
    message: String,
    _subscriptions: Vec<Subscription>,
}
impl EventEmitter<Opened> for ConnectionPanel {}

impl ConnectionPanel {
    pub(crate) fn new(
        remote: Rc<Client<Fetch>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let label = cx.new(|cx| TextInput::new("Connection name", cx));
        let url = cx.new(|cx| TextInput::new("sftp://user@host/folder or https://host/dav/", cx));
        let username = cx.new(|cx| TextInput::new("User name (optional when included in URL)", cx));
        let password = cx.new(|cx| {
            let mut input = TextInput::new(
                "Password / passphrase (empty: saved credential or SSH agent)",
                cx,
            );
            input.set_masked(true, cx);
            input
        });
        let subscriptions = [&url, &username, &password]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, event, _, cx| {
                    if matches!(event, InputEvent::Confirm) {
                        this.connect(cx);
                    }
                })
            })
            .collect();
        let mut panel = Self {
            remote,
            label,
            url,
            username,
            password,
            allow_http: false,
            remember: false,
            busy: false,
            entries: vec![],
            pending: None,
            message: String::new(),
            _subscriptions: subscriptions,
        };
        panel.refresh(cx);
        panel
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            let result = remote.execute(Command::Remote(RemoteCommand::List)).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Reply::Connections(entries)) => this.entries = entries,
                    Err(error) => this.message = error.message,
                    _ => (),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let password = self.password.read(cx).text().to_owned();
        let username = self.username.read(cx).text().to_owned();
        let form = Connect {
            label: self.label.read(cx).text().to_owned(),
            url: self.url.read(cx).text().to_owned(),
            username: (!username.is_empty()).then_some(username),
            password: (!password.is_empty()).then_some(password),
            allow_http: self.allow_http,
            remember: self.remember,
        };
        self.busy = true;
        self.pending = None;
        self.message = "Connecting…".into();
        cx.notify();
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            let result = remote
                .execute(Command::Remote(RemoteCommand::Connect(form)))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Reply::Connected(connection)) => {
                        this.password.update(cx, |input, cx| input.set_text("", cx));
                        this.message = "Connected".into();
                        this.refresh(cx);
                        cx.emit(Opened(connection));
                    }
                    Ok(Reply::HostKey(key)) => {
                        this.pending = Some(key);
                        this.message =
                            "Verify the observed SSH host key before trusting this server".into();
                    }
                    Err(error) => this.message = error.message,
                    _ => this.message = "Unexpected connection response".into(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_key(&mut self, accept: bool, cx: &mut Context<Self>) {
        let Some(key) = self.pending.take() else {
            return;
        };
        let remote = Rc::clone(&self.remote);
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = remote
                .execute(Command::Remote(RemoteCommand::ConfirmKey {
                    challenge: key.id,
                    accept,
                }))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(_) if accept => this.connect(cx),
                    Ok(_) => this.message = "Connection cancelled; the key was not trusted".into(),
                    Err(error) => this.message = error.message,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn manage(&mut self, command: RemoteCommand, cx: &mut Context<Self>) {
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            let result = remote.execute(Command::Remote(command)).await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.message = error.message;
                }
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn edit(&mut self, entry: &Connection, cx: &mut Context<Self>) {
        self.label
            .update(cx, |input, cx| input.set_text(entry.label.clone(), cx));
        self.url
            .update(cx, |input, cx| input.set_text(entry.url.clone(), cx));
        self.username.update(cx, |input, cx| input.set_text("", cx));
        self.password.update(cx, |input, cx| input.set_text("", cx));
        self.pending = None;
        cx.notify();
    }

    fn saved(&self, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        self.entries
            .iter()
            .map(|entry| {
                let open = entry.clone();
                let edit = entry.clone();
                let id = entry.id;
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme::line())
                    .py_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(gpui::px(240.))
                            .overflow_hidden()
                            .child(entry.label.clone())
                            .child(
                                div()
                                    .text_color(theme::text_muted())
                                    .child(entry.url.clone()),
                            ),
                    )
                    .child(
                        Button::new(("open-remote", id), "Open")
                            .disabled(!entry.connected)
                            .on_click(
                                cx.listener(move |_, _, _, cx| cx.emit(Opened(open.clone()))),
                            ),
                    )
                    .child(
                        Button::new(("edit-remote", id), "Edit / reconnect")
                            .on_click(cx.listener(move |this, _, _, cx| this.edit(&edit, cx))),
                    )
                    .child(
                        Button::new(("disconnect-remote", id), "Disconnect")
                            .disabled(!entry.connected)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.manage(RemoteCommand::Disconnect { id }, cx);
                            })),
                    )
                    .child(
                        Button::new(("remove-remote", id), "Remove").on_click(cx.listener(
                            move |this, _, _, cx| this.manage(RemoteCommand::Remove { id }, cx),
                        )),
                    )
            })
            .collect()
    }
}

impl ConnectionPanel {
    fn controls(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_wrap()
            .flex_shrink_0()
            .gap_2()
            .child(
                Button::new(
                    "allow-http",
                    if self.allow_http {
                        "[x] HTTP credentials allowed (unencrypted)"
                    } else {
                        "[ ] Allow HTTP credentials (unencrypted)"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.allow_http = !this.allow_http;
                    cx.notify();
                })),
            )
            .child(
                Button::new(
                    "remember-credentials",
                    if self.remember {
                        "[x] Remember in server OS keychain"
                    } else {
                        "[ ] Remember in server OS keychain"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.remember = !this.remember;
                    cx.notify();
                })),
            )
            .child(
                Button::new(
                    "connect",
                    if self.busy {
                        "Connecting…"
                    } else {
                        "Connect"
                    },
                )
                .disabled(self.busy)
                .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
            )
    }

    fn key_confirmation(&self, key: &HostKeyChallenge, cx: &mut Context<Self>) -> gpui::Div {
        div().flex().flex_col().flex_shrink_0().gap_2().p_3().border_1().border_color(theme::line())
            .when(key.changed, |view| view.child("HOST KEY CHANGED: compare this fingerprint with the server administrator before continuing."))
            .child(format!("{} · {}", key.host, key.algorithm))
            .child(key.fingerprint.clone())
            .child(div().flex().flex_wrap().gap_2()
                .child(Button::new("trust-host-key", "Trust this key and reconnect")
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_key(true, cx))))
                .child(Button::new("reject-host-key", "Cancel")
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_key(false, cx)))))
    }
}

impl Render for ConnectionPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = (window.bounds().size.height * 0.5).min(gpui::px(480.));
        div()
            .id("connections-panel")
            .h(height)
            .flex_shrink_0()
            .overflow_y_scroll()
            .border_b_1()
            .border_color(theme::line())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .gap_2()
                    .p_3()
                    .child(
                        div()
                            .text_size(gpui::px(18.))
                            .child("SFTP / WebDAV connections"),
                    )
                    .child(self.label.clone())
                    .child(self.url.clone())
                    .child(self.username.clone())
                    .child(self.password.clone())
                    .child(self.controls(cx))
                    .when_some(self.pending.as_ref(), |view, key| {
                        view.child(self.key_confirmation(key, cx))
                    })
                    .child(self.message.clone())
                    .children(self.saved(cx)),
            )
    }
}
