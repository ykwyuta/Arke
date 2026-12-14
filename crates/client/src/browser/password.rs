//! Extracting a password-protected archive: the extraction runs without a password first; when
//! its job fails for want of one, a sheet asks for it and runs the extraction again with it.
use super::*;

/// An extraction this page started, by its job.
pub(super) struct Extraction {
    path: String,
    destination: String,
    /// It was given a password (a failure then means a wrong one).
    with_password: bool,
}

/// The sheet asking for an archive's password.
pub(super) struct PasswordAsk {
    path: String,
    destination: String,
    wrong: bool,
    input: Entity<TextInput>,
    _confirm: Subscription,
}

impl Browser {
    /// Extracts `path` into the new folder `destination`.
    pub(super) fn extract(
        &mut self,
        path: String,
        destination: String,
        password: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let with_password = password.is_some();
        let operation = Operation::Extract {
            path: path.clone(),
            destination: destination.clone(),
            password: password.map(arke_protocol::Secret),
        };
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            let result = remote.execute(Command::Operate(operation)).await;
            let _ = this.update(cx, |this, cx| {
                this.message = match result {
                    Ok(Reply::JobStarted(id)) => {
                        this.extractions.insert(
                            id,
                            Extraction {
                                path,
                                destination,
                                with_password,
                            },
                        );
                        format!("Queued operation {id}")
                    }
                    Ok(_) => "Unexpected service response".into(),
                    Err(error) => error.message,
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks for the password of the extractions that failed for want of it.
    pub(super) fn ask_passwords(&mut self, jobs: &[arke_protocol::Job], cx: &mut Context<Self>) {
        for job in jobs {
            let ended = !matches!(
                job.state,
                arke_protocol::JobState::Queued | arke_protocol::JobState::Running
            );
            if !ended {
                continue;
            }
            let Some(extraction) = self.extractions.remove(&job.id) else {
                continue;
            };
            if job.state == arke_protocol::JobState::Failed && job.needs_password {
                self.ask_password(extraction, cx);
            }
        }
    }

    fn ask_password(&mut self, extraction: Extraction, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            let mut input = TextInput::new("Password", cx);
            input.set_masked(true, cx);
            input
        });
        let confirm = cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Confirm) {
                this.retry_with_password(cx);
            }
        });
        self.password_ask = Some(PasswordAsk {
            path: extraction.path,
            destination: extraction.destination,
            wrong: extraction.with_password,
            input,
            _confirm: confirm,
        });
        cx.notify();
    }

    fn retry_with_password(&mut self, cx: &mut Context<Self>) {
        let Some(ask) = self.password_ask.take() else {
            return;
        };
        let password = ask.input.read(cx).text().to_owned();
        if password.is_empty() {
            self.password_ask = Some(ask);
            return;
        }
        self.extract(ask.path, ask.destination, Some(password), cx);
        cx.notify();
    }

    /// The password sheet, while an extraction waits for its password.
    pub(super) fn password_view(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let ask = self.password_ask.as_ref()?;
        let note = if ask.wrong {
            format!(
                "The password did not open {}. Try again.",
                chrome::leaf(&ask.path)
            )
        } else {
            format!(
                "{} is protected by a password. It extracts into {}.",
                chrome::leaf(&ask.path),
                ask.destination
            )
        };
        Some(
            crate::sheet::sheet(
                "archive-password",
                "Archive password",
                cx.listener(|this, _, _, cx| {
                    this.password_ask = None;
                    cx.notify();
                }),
            )
            .child(crate::sheet::note(note))
            .child(
                crate::sheet::sheet_row("Password").child(
                    crate::sheet::row_controls()
                        .child(
                            div()
                                .w(px(280.))
                                .child(arke_ui::components::field(&ask.input, window, cx)),
                        )
                        .child(
                            Button::new("archive-password-extract", "Extract")
                                .variant(ButtonVariant::Primary)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.retry_with_password(cx)),
                                ),
                        ),
                ),
            ),
        )
    }
}
