//! The connection manager uses the original hub's credential and host-key decisions.
use crate::{Client, transport::Fetch};
use arke_protocol::{
    Command, Connect, Connection, HostKeyChallenge, KnownHost, RemoteCommand, Reply,
};
use arke_ui::assets::Icon;
use arke_ui::{
    components::{Button, ButtonVariant, Checkbox, IconButton, field},
    text_input::{InputEvent, TextInput},
    theme,
};
use gpui::{Entity, EventEmitter, Subscription, Window, div, prelude::*};
use std::rc::Rc;

/// What the panel asks of the browser.
pub(crate) enum ConnectionEvent {
    /// A validated saved location was opened.
    Opened(Connection),
    /// The panel's close button.
    Closed,
}
pub(crate) struct ConnectionPanel {
    remote: Rc<Client<Fetch>>,
    label: Entity<TextInput>,
    url: Entity<TextInput>,
    username: Entity<TextInput>,
    password: Entity<TextInput>,
    allow_http: bool,
    remember: bool,
    /// The private keys of the server's account an SFTP location can sign in with.
    keys: Vec<String>,
    /// The one chosen; none signs in with the password or the SSH agent.
    key: Option<String>,
    busy: bool,
    entries: Vec<Connection>,
    /// The SFTP host keys the server trusts.
    hosts: Vec<KnownHost>,
    pending: Option<HostKeyChallenge>,
    message: String,
    _subscriptions: Vec<Subscription>,
}
impl EventEmitter<ConnectionEvent> for ConnectionPanel {}

impl ConnectionPanel {
    pub(crate) fn new(
        remote: Rc<Client<Fetch>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let label = cx.new(|cx| TextInput::new("My server", cx));
        let url = cx.new(|cx| TextInput::new("sftp://user@host/folder or https://host/dav/", cx));
        let username = cx.new(|cx| TextInput::new("Optional when the address has it", cx));
        let password = cx.new(|cx| {
            let mut input = TextInput::new("Empty: a saved credential or the SSH agent", cx);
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
            keys: vec![],
            key: None,
            busy: false,
            entries: vec![],
            hosts: vec![],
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
            let keys = remote
                .execute(Command::Remote(RemoteCommand::SshKeys))
                .await;
            let hosts = remote
                .execute(Command::Remote(RemoteCommand::KnownHosts))
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Reply::SshKeys(keys)) = keys {
                    this.keys = keys;
                }
                if let Ok(Reply::KnownHosts(hosts)) = hosts {
                    this.hosts = hosts;
                }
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
            key: self.key.clone(),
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
                        cx.emit(ConnectionEvent::Opened(connection));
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
        self.key.clone_from(&entry.key);
        self.pending = None;
        cx.notify();
    }

    /// The private key row: none (the password or the SSH agent) or one of the server's keys.
    fn key_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        let none = crate::sheet::choice("ssh-key-none", "Password or agent", self.key.is_none())
            .on_click(cx.listener(|this, _, _, cx| {
                this.key = None;
                cx.notify();
            }));
        let keys = self.keys.iter().enumerate().map(|(i, name)| {
            let chosen = name.clone();
            crate::sheet::choice(
                ("ssh-key", i),
                name.clone(),
                self.key.as_ref() == Some(name),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.key = Some(chosen.clone());
                cx.notify();
            }))
        });
        crate::sheet::sheet_row("SFTP key").child(
            crate::sheet::row_controls()
                .child(
                    arke_ui::components::Segmented::new()
                        .child(none)
                        .children(keys),
                )
                .when(self.key.is_some(), |row| {
                    row.child(crate::sheet::note(
                        "A key in the server's ~/.ssh; the password field takes its passphrase.",
                    ))
                }),
        )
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
                    .gap(theme::s_6())
                    .px(theme::s_8())
                    .py(theme::s_6())
                    .rounded(theme::r_8())
                    .hover(|row| row.bg(theme::wash()))
                    .child(div().size(theme::s_8()).flex_none().rounded_full().bg(
                        if entry.connected {
                            gpui::rgb(0x0034_a853)
                        } else {
                            theme::text_subtle()
                        },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(gpui::px(200.))
                            .overflow_hidden()
                            .child(entry.label.clone())
                            .child(
                                div()
                                    .text_size(theme::fs_12())
                                    .text_color(theme::text_muted())
                                    .child(entry.url.clone()),
                            ),
                    )
                    .child(
                        Button::new(("open-remote", id), "Open")
                            .variant(ButtonVariant::Primary)
                            .disabled(!entry.connected)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ConnectionEvent::Opened(open.clone()));
                            })),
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
                        IconButton::new(("remove-remote", id), Icon::Trash, "Remove")
                            .danger(true)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.manage(RemoteCommand::Remove { id }, cx);
                            })),
                    )
            })
            .collect()
    }
}

impl ConnectionPanel {
    /// The trusted host keys, each removable after a confirmation.
    fn trusted_hosts(&self, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        self.hosts
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let host = entry.host.clone();
                let algorithm = entry.algorithm.clone();
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(theme::s_6())
                    .px(theme::s_8())
                    .py(theme::s_4())
                    .rounded(theme::r_8())
                    .hover(|row| row.bg(theme::wash()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(gpui::px(200.))
                            .overflow_hidden()
                            .child(format!("{} · {}", entry.host, entry.algorithm))
                            .child(
                                div()
                                    .font_family(theme::mono_font())
                                    .text_size(theme::fs_12())
                                    .text_color(theme::text_muted())
                                    .child(if entry.fingerprint.is_empty() {
                                        "Unreadable key".to_owned()
                                    } else {
                                        entry.fingerprint.clone()
                                    }),
                            ),
                    )
                    .child(
                        Button::new(("forget-host", i), "Remove")
                            .variant(ButtonVariant::Subtle)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let message = format!(
                                    "Stop trusting the {algorithm} key of {host}? \
                                     The next connection asks again."
                                );
                                if web_sys::window()
                                    .and_then(|window| window.confirm_with_message(&message).ok())
                                    == Some(true)
                                {
                                    this.manage(
                                        RemoteCommand::ForgetHost {
                                            host: host.clone(),
                                            algorithm: algorithm.clone(),
                                        },
                                        cx,
                                    );
                                }
                            })),
                    )
            })
            .collect()
    }

    fn controls(&self, cx: &mut Context<Self>) -> gpui::Div {
        let http = cx.listener(|this, on: &bool, _, cx| {
            this.allow_http = *on;
            cx.notify();
        });
        let remember = cx.listener(|this, on: &bool, _, cx| {
            this.remember = *on;
            cx.notify();
        });
        crate::sheet::row_controls()
            .child(
                Checkbox::new(
                    "allow-http",
                    "Allow credentials over plain HTTP",
                    self.allow_http,
                )
                .on_toggle(move |on, window, cx| http(&on, window, cx)),
            )
            .child(
                Checkbox::new(
                    "remember-credentials",
                    "Remember in the server's keychain",
                    self.remember,
                )
                .on_toggle(move |on, window, cx| remember(&on, window, cx)),
            )
            .child(div().flex_1())
            .child(
                Button::new(
                    "connect",
                    if self.busy {
                        "Connecting…"
                    } else {
                        "Connect"
                    },
                )
                .variant(ButtonVariant::Primary)
                .disabled(self.busy)
                .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
            )
    }

    fn key_confirmation(&self, key: &HostKeyChallenge, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(theme::s_6())
            .p(theme::s_12())
            .max_w(gpui::px(760.))
            .rounded(theme::r_8())
            .bg(theme::wash())
            .border_1()
            .border_color(theme::line())
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(if key.changed {
                        "The server's host key has CHANGED"
                    } else {
                        "Trust this server?"
                    }),
            )
            .when(key.changed, |view| {
                view.child(
                    "Compare this fingerprint with the server's administrator before continuing.",
                )
            })
            .child(
                div()
                    .text_color(theme::text_muted())
                    .child(format!("{} · {}", key.host, key.algorithm)),
            )
            .child(
                div()
                    .font_family(theme::mono_font())
                    .text_size(theme::fs_13())
                    .child(key.fingerprint.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(theme::s_6())
                    .child(
                        Button::new("trust-host-key", "Trust this key and reconnect")
                            .variant(ButtonVariant::Primary)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_key(true, cx))),
                    )
                    .child(
                        Button::new("reject-host-key", "Cancel")
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_key(false, cx))),
                    ),
            )
    }
}

impl Render for ConnectionPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let labelled = |label: &'static str, input: &Entity<TextInput>| {
            crate::sheet::sheet_row(label).child(div().flex_1().child(field(input, window, cx)))
        };
        let form = div()
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .max_w(gpui::px(760.))
            .child(labelled("Name", &self.label))
            .child(labelled("Address", &self.url))
            .child(labelled("User name", &self.username))
            .child(labelled(
                if self.key.is_some() {
                    "Passphrase"
                } else {
                    "Password"
                },
                &self.password,
            ))
            .when(!self.keys.is_empty() || self.key.is_some(), |form| {
                form.child(self.key_row(cx))
            })
            .child(crate::sheet::sheet_row("").child(self.controls(cx)));
        crate::sheet::sheet(
            "connections-panel",
            "SFTP and WebDAV connections",
            cx.listener(|_, _, _, cx| cx.emit(ConnectionEvent::Closed)),
        )
        .max_h((window.bounds().size.height * 0.6).min(gpui::px(560.)))
        .child(form)
        .when_some(self.pending.as_ref(), |view, key| {
            view.child(self.key_confirmation(key, cx))
        })
        .when(!self.message.is_empty(), |view| {
            view.child(crate::sheet::note(self.message.clone()))
        })
        .when(!self.entries.is_empty(), |view| {
            view.child(
                div()
                    .pt(theme::s_8())
                    .text_size(theme::fs_13())
                    .text_color(theme::text_muted())
                    .child("Saved locations"),
            )
        })
        .children(self.saved(cx))
        .when(!self.hosts.is_empty(), |view| {
            view.child(
                div()
                    .pt(theme::s_8())
                    .text_size(theme::fs_13())
                    .text_color(theme::text_muted())
                    .child("Trusted SSH hosts"),
            )
        })
        .children(self.trusted_hosts(cx))
    }
}
