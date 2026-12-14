//! GPUI's browser platform, using the same controls, icons and theme as desktop Arke.
use arke_types::selection::Selection;
use std::borrow::Cow;
use std::rc::Rc;
use std::time::Duration;

use arke_protocol::{Command, Entry, JobState, Listing, Operation, Reply};
use arke_ui::assets::{Assets, Icon};
use arke_ui::components::{Button, ButtonVariant};
use arke_ui::text_input::{self, InputEvent, TextInput};
use arke_ui::theme;
use gpui::{
    Application, AsyncApp, ClickEvent, Entity, FocusHandle, Focusable as _, KeyDownEvent,
    MouseButton, Subscription, WeakEntity, Window, WindowOptions, div, prelude::*, px, svg,
    uniform_list,
};
use wasm_bindgen::prelude::*;

use crate::paths::parent;
use crate::{Client, transport::Fetch};

mod chrome;
mod context_menu;
mod home;
mod password;
mod recycle_bin;
use home::HOME;
mod dnd;
pub(crate) use chrome::format_size;
mod keys;
mod live;
mod photos;
mod state;
mod terminal;
mod tools;
mod uploads;
mod views;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    View,
    Tools,
    Shelf,
    Jobs,
    RecycleBin,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Persistence {
    Idle,
    Saving,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QueueState {
    Running,
    Paused,
}

type Remote = Rc<Client<Fetch>>;

struct Navigation {
    tab: usize,
    pane: usize,
    generation: u64,
    path: String,
}

struct Pane {
    watch: Option<arke_protocol::WatchStatus>,
    watch_path: String,
    reveal: Option<String>,
    scroll: gpui::UniformListScrollHandle,
    photos: std::cell::RefCell<Option<photos::Layout>>,
    listing: Rc<Listing>,
    selected: Selection<Entry>,
    history: Vec<String>,
    position: usize,
    generation: u64,
    recursive: bool,
    path_input: Entity<TextInput>,
    search_input: Entity<TextInput>,
    /// The path bar shows the path box instead of the folders.
    editing_path: bool,
    /// Listed with view settings since changed: loaded again when its tab is shown.
    stale: bool,
}

struct Tab {
    panes: [Pane; 2],
    split: bool,
}

struct UploadPicker {
    input: web_sys::HtmlInputElement,
    _handler: Closure<dyn FnMut(web_sys::Event)>,
}
impl Drop for UploadPicker {
    fn drop(&mut self) {
        self.input.remove();
    }
}

struct Browser {
    remote: Remote,
    thumbnails: std::collections::HashMap<String, Option<photos::Thumbnail>>,
    thumbnail_generation: u64,
    listings: std::collections::HashMap<String, Rc<Listing>>,
    tabs: Vec<Tab>,
    closed_tabs: Vec<arke_protocol::SavedTab>,
    tab: usize,
    active: usize,
    subscriptions: Vec<Subscription>,
    clipboard: Option<(Vec<String>, bool)>,
    message: String,
    preview: Option<Entity<crate::preview::PreviewPane>>,
    preview_generation: u64,
    connections: Option<Entity<crate::connections::ConnectionPanel>>,
    connection_events: Option<Subscription>,
    jobs: Vec<arke_protocol::Job>,
    conflicts: Option<Entity<crate::conflicts::ConflictPanel>>,
    conflict_events: Option<Subscription>,
    focus: FocusHandle,
    dark: bool,
    preferences: arke_protocol::Preferences,
    state_loaded: bool,
    state_generation: u64,
    persistence: Persistence,
    load_generation: u64,
    panel: Option<Panel>,
    queue_state: QueueState,
    properties: Option<arke_protocol::Properties>,
    indexed: bool,
    /// The window's width at the last render, which decides the columns shown.
    width: gpui::Pixels,
    /// On a narrow window the sidebar is a drawer over the files.
    drawer: Drawer,
    /// Where the Tools menu opens: under the button that opened it.
    menu_at: gpui::Point<gpui::Pixels>,
    /// The names of saved remote locations, by the first segment of their paths.
    remote_names: std::collections::HashMap<String, String>,
    index_status: Option<arke_protocol::IndexStatus>,
    upload_picker: Option<UploadPicker>,
    /// Picks a whole folder to upload.
    folder_picker: Option<UploadPicker>,
    /// Uploads under way.
    uploads: Vec<uploads::Upload>,
    /// The folder whose listings leave the message line as it is, until another folder is
    /// shown: the line tells what was just done in it (an upload).
    kept_message: Option<String>,
    terminal: Option<terminal::TerminalDock>,
    /// The right-click menu, while it is open.
    context_menu: Option<context_menu::ContextMenu>,
    /// The Home page's recent visits, once loaded.
    recent: Option<Vec<arke_protocol::RecentVisit>>,
    /// Extractions started here, by job, until they end.
    extractions: std::collections::HashMap<u64, password::Extraction>,
    /// The sheet asking for an archive's password.
    password_ask: Option<password::PasswordAsk>,
    /// The Recycle Bin's items, once loaded.
    recycled: Option<Vec<arke_protocol::RecycledEntry>>,
    /// Takes files dropped from the computer onto the page.
    _file_drops: Option<Closure<dyn FnMut(web_sys::DragEvent)>>,
}

impl Browser {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut browser = Self {
            remote: Rc::new(Client::new(Fetch)),
            thumbnails: std::collections::HashMap::default(),
            thumbnail_generation: 0,
            listings: std::collections::HashMap::default(),
            tabs: vec![],
            closed_tabs: vec![],
            tab: 0,
            active: 0,
            subscriptions: vec![],
            clipboard: None,
            message: "Connecting…".into(),
            preview: None,
            preview_generation: 0,
            connections: None,
            connection_events: None,
            jobs: vec![],
            conflicts: None,
            conflict_events: None,
            focus,
            dark: false,
            preferences: arke_protocol::Preferences::default(),
            state_loaded: false,
            state_generation: 0,
            persistence: Persistence::Idle,
            load_generation: 0,
            panel: None,
            queue_state: QueueState::Running,
            properties: None,
            indexed: false,
            width: px(1280.),
            drawer: Drawer::Closed,
            menu_at: gpui::Point::default(),
            remote_names: std::collections::HashMap::new(),
            index_status: None,
            upload_picker: Self::make_upload_picker(cx, false),
            folder_picker: Self::make_upload_picker(cx, true),
            uploads: vec![],
            kept_message: None,
            terminal: None,
            context_menu: None,
            recent: None,
            extractions: std::collections::HashMap::new(),
            password_ask: None,
            recycled: None,
            _file_drops: Self::listen_for_file_drops(cx),
        };
        browser.add_tab(window, cx);
        browser.restore_state(window, cx);
        browser.load_remote_names(cx);
        browser.restore_terminals(cx);
        browser.poll(cx);
        browser
    }

    fn add_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() >= 64 {
            return;
        }
        let tab = self.tabs.len();
        let panes = std::array::from_fn(|pane| {
            let path_input = cx.new(|cx| {
                let mut input = TextInput::new("Folder path", cx);
                input.set_text("/", cx);
                input
            });
            let search_input = cx.new(|cx| TextInput::new("Search (Ctrl+F)", cx));
            self.subscriptions.push(cx.subscribe_in(
                &path_input,
                window,
                move |this, input, event, _, cx| {
                    if matches!(event, InputEvent::Confirm) {
                        this.tab = tab;
                        this.active = pane;
                        this.tabs[tab].panes[pane].editing_path = false;
                        let path = input.read(cx).text().to_owned();
                        this.navigate(path, true, cx);
                    }
                },
            ));
            self.subscriptions.push(cx.subscribe_in(
                &search_input,
                window,
                move |this, input, event, _, cx| {
                    if matches!(event, InputEvent::Changed | InputEvent::Confirm) {
                        this.tab = tab;
                        this.active = pane;
                        if matches!(event, InputEvent::Confirm) {
                            let query = input.read(cx).text().trim().to_owned();
                            if !query.is_empty() {
                                this.preferences.history.retain(|old| old != &query);
                                this.preferences.history.insert(0, query);
                                this.preferences.history.truncate(200);
                                this.save_state(cx);
                            }
                        }
                        this.load(tab, pane, cx);
                    }
                },
            ));
            Pane {
                watch: None,
                watch_path: String::new(),
                reveal: None,
                scroll: gpui::UniformListScrollHandle::new(),
                photos: std::cell::RefCell::new(None),
                listing: Rc::new(Listing {
                    path: "/".into(),
                    entries: vec![],
                }),
                selected: Selection::default(),
                history: vec!["/".into()],
                position: 0,
                generation: 0,
                recursive: false,
                path_input,
                search_input,
                editing_path: false,
                stale: false,
            }
        });
        self.tabs.push(Tab {
            panes,
            split: false,
        });
        self.tab = tab;
        self.active = 0;
        self.load(tab, 0, cx);
        self.load(tab, 1, cx);
        self.save_state(cx);
        cx.notify();
    }

    fn browse_command(
        &self,
        tab: usize,
        pane: usize,
        cx: &Context<Self>,
    ) -> (String, bool, Command) {
        let state = &self.tabs[tab].panes[pane];
        let query = state.search_input.read(cx).text().to_owned();
        let path = state.listing.path.clone();
        let recursive = !query.is_empty() && (state.recursive || query.contains("content:"));
        let indexed = self.indexed && !query.is_empty();
        let command = if indexed {
            Command::IndexedSearch {
                query,
                hidden: self.preferences.view.hidden,
            }
        } else if recursive {
            Command::Search {
                path: path.clone(),
                query,
                hidden: self.preferences.view.hidden,
            }
        } else {
            Command::Browse {
                path: path.clone(),
                query,
                options: self.preferences.view.clone(),
            }
        };
        (path, indexed, command)
    }

    fn load(&mut self, tab: usize, pane: usize, cx: &mut Context<Self>) {
        self.load_generation += 1;
        let state = &mut self.tabs[tab].panes[pane];
        state.stale = false;
        state.generation = self.load_generation;
        let generation = state.generation;
        if state.listing.path == HOME {
            Rc::make_mut(&mut state.listing).entries.clear();
            state.selected.clear();
            self.load_recent(cx);
            return;
        }
        let (path, indexed, command) = self.browse_command(tab, pane, cx);
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            // Native inputs can emit several changes during IME composition; only send the latest.
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let current = this
                .update(cx, |this, _| {
                    this.tabs
                        .get(tab)
                        .is_some_and(|tab| tab.panes[pane].generation == generation)
                })
                .unwrap_or(false);
            if !current {
                return;
            }
            let result = remote.execute(command).await;
            if let Ok(Reply::SearchStarted(search)) = &result {
                let search = *search;
                Self::track_search(
                    remote,
                    this,
                    cx,
                    Navigation {
                        tab,
                        pane,
                        generation,
                        path,
                    },
                    search,
                )
                .await;
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let Some(state) = this.tabs.get_mut(tab).map(|tab| &mut tab.panes[pane]) else {
                    return;
                };
                if state.generation != generation {
                    return;
                }
                match result {
                    Ok(Reply::Listing(mut listing)) => {
                        if indexed {
                            listing.path.clone_from(&path);
                        }
                        state.selected.retain_visible(&listing.entries);
                        state.listing = Rc::new(listing);
                        if let Some(name) = state.reveal.take()
                            && let Some(position) = state
                                .listing
                                .entries
                                .iter()
                                .position(|e| e.name.as_ref() == name)
                        {
                            state.selected.select_only(&state.listing.entries, position);
                        }
                        if this.listings.len() > 64 {
                            this.listings.clear();
                        }
                        this.listings
                            .insert(state.listing.path.clone(), Rc::clone(&state.listing));
                        let path = state.listing.path.clone();
                        if this.tab == tab
                            && this.active == pane
                            && this.kept_message.as_ref() != Some(&path)
                        {
                            this.message.clear();
                            this.kept_message = None;
                        }
                        this.watch(tab, pane, path.clone(), cx);
                        if this.preferences.view.mode == arke_protocol::ViewMode::Columns {
                            this.cache_ancestors(path, cx);
                        }
                    }
                    Ok(_) => this.message = "Unexpected service response".into(),
                    Err(error) => this.message = error.message,
                }
                cx.notify();
            });
        })
        .detach();
    }

    async fn track_search(
        remote: Remote,
        this: WeakEntity<Self>,
        cx: &mut AsyncApp,
        navigation: Navigation,
        search: u64,
    ) {
        let Navigation {
            tab,
            pane,
            generation,
            path,
        } = navigation;
        loop {
            let result = remote.execute(Command::SearchStatus { search }).await;
            let mut finished = false;
            let current = this
                .update(cx, |this, cx| {
                    let Some(state) = this.tabs.get_mut(tab).map(|tab| &mut tab.panes[pane]) else {
                        return false;
                    };
                    if state.generation != generation {
                        return false;
                    }
                    match result {
                        Ok(Reply::Search(snapshot)) => {
                            finished = !snapshot.searching;
                            state.selected.retain_visible(&snapshot.entries);
                            state.listing = Rc::new(Listing {
                                path: path.clone(),
                                entries: snapshot.entries,
                            });
                            this.message = format!(
                                "{} matches · {} scanned{}",
                                snapshot.matched,
                                snapshot.scanned,
                                if snapshot.truncated {
                                    " · scan limit reached"
                                } else {
                                    ""
                                }
                            );
                        }
                        Err(error) => {
                            this.message = error.message;
                            finished = true;
                        }
                        _ => {
                            finished = true;
                        }
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !current || finished {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
        }
        let _ = remote.execute(Command::CancelSearch { search }).await;
    }

    fn navigate(&mut self, path: String, remember: bool, cx: &mut Context<Self>) {
        if remember {
            self.record_visit(path.clone(), cx);
        }
        self.drawer = Drawer::Closed;
        let pane = &mut self.tabs[self.tab].panes[self.active];
        pane.editing_path = false;
        Rc::make_mut(&mut pane.listing).path.clone_from(&path);
        Rc::make_mut(&mut pane.listing).entries.clear();
        pane.selected.clear();
        pane.search_input
            .update(cx, |input, cx| input.set_text("", cx));
        pane.path_input
            .update(cx, |input, cx| input.set_text(path.clone(), cx));
        if remember {
            pane.history.truncate(pane.position + 1);
            pane.history.push(path);
            pane.position += 1;
        }
        self.load(self.tab, self.active, cx);
        self.save_state(cx);
        cx.notify();
    }

    fn history(&mut self, delta: isize, cx: &mut Context<Self>) {
        let pane = &mut self.tabs[self.tab].panes[self.active];
        let next = pane
            .position
            .saturating_add_signed(delta)
            .min(pane.history.len() - 1);
        pane.position = next;
        let path = pane.history[next].clone();
        self.navigate(path, false, cx);
    }

    fn selected(&self) -> Vec<String> {
        let pane = &self.tabs[self.tab].panes[self.active];
        pane.listing
            .entries
            .iter()
            .filter(|entry| pane.selected.contains(&entry.path))
            .map(|entry| entry.path.clone())
            .collect()
    }

    fn operate(&mut self, operation: Operation, cx: &mut Context<Self>) {
        let command = match operation {
            Operation::Copy { paths, destination }
                if !destination.starts_with("remote://")
                    && paths.iter().all(|p| !p.starts_with("remote://")) =>
            {
                Command::PlanCopy {
                    paths,
                    destination,
                    moving: false,
                }
            }
            Operation::Move { paths, destination }
                if !destination.starts_with("remote://")
                    && paths.iter().all(|p| !p.starts_with("remote://")) =>
            {
                Command::PlanCopy {
                    paths,
                    destination,
                    moving: true,
                }
            }
            operation => Command::Operate(operation),
        };
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            let result = remote.execute(command).await;
            let _ = this.update(cx, |this, cx| {
                this.message = match result {
                    Ok(Reply::CopyPlan(plan)) => {
                        let panel = cx.new(|_| {
                            crate::conflicts::ConflictPanel::new(Rc::clone(&remote), plan)
                        });
                        this.conflict_events = Some(cx.subscribe(
                            &panel,
                            |this, _, event: &crate::conflicts::Resolved, cx| {
                                this.message.clone_from(&event.0);
                                this.conflicts = None;
                                this.conflict_events = None;
                                cx.notify();
                            },
                        ));
                        this.conflicts = Some(panel);
                        "Choose how to resolve name conflicts".into()
                    }
                    Ok(Reply::Done) => "No files selected".into(),
                    Ok(Reply::JobStarted(id)) => format!("Queued operation {id}"),
                    Ok(_) => "Unexpected service response".into(),
                    Err(error) => error.message,
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn poll(&self, cx: &mut Context<Self>) {
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            loop {
                let ids = this
                    .update(cx, |this, _| {
                        this.tabs
                            .iter()
                            .flat_map(|tab| tab.panes.iter())
                            .filter_map(|pane| pane.watch.as_ref().map(|w| w.id))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let watches = if ids.is_empty() {
                    None
                } else {
                    remote
                        .execute(Command::WatchStatus { watches: ids })
                        .await
                        .ok()
                };
                let result = remote.execute(Command::Jobs).await;
                let index = if this
                    .update(cx, |this, _| {
                        this.indexed || this.panel == Some(Panel::View)
                    })
                    .unwrap_or(false)
                {
                    remote.execute(Command::IndexStatus).await.ok()
                } else {
                    None
                };
                if this
                    .update(cx, |this, cx| {
                        if let Some(Reply::Watches(watches)) = watches {
                            this.changed(watches, cx);
                        }
                        if let Some(Reply::IndexStatus(status)) = index {
                            this.index_status = Some(status);
                        }
                        if let Ok(Reply::Jobs(jobs)) = result {
                            let changed = jobs.len() != this.jobs.len()
                                || jobs.iter().zip(&this.jobs).any(|(a, b)| a.state != b.state);
                            if changed {
                                if this.panel == Some(Panel::RecycleBin) {
                                    this.load_recycle_bin(cx);
                                }
                                for tab in 0..this.tabs.len() {
                                    this.load(tab, 0, cx);
                                    this.load(tab, 1, cx);
                                }
                            }
                            this.ask_passwords(&jobs, cx);
                            this.jobs = jobs;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(700))
                    .await;
            }
        })
        .detach();
    }

    fn open(&mut self, item: Entry, cx: &mut Context<Self>) {
        self.connections = None;
        self.connection_events = None;
        if item.directory {
            self.navigate(item.path, true, cx);
            return;
        }
        self.open_file(item.path, cx);
    }

    /// Shows a file in the preview, and remembers it was opened.
    fn open_file(&mut self, path: String, cx: &mut Context<Self>) {
        self.record_visit(path.clone(), cx);
        self.preview_generation += 1;
        let generation = self.preview_generation;
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            let result = remote
                .execute(Command::Preview { path: path.clone() })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.preview_generation != generation {
                    return;
                }
                match result {
                    Ok(reply) => {
                        match crate::preview::PreviewPane::new(Rc::clone(&remote), path, reply) {
                            Ok(preview) => this.preview = Some(cx.new(|_| preview)),
                            Err(message) => this.message = message,
                        }
                    }
                    Err(error) => this.message = error.message,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn close_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_generation += 1;
        self.preview = None;
        cx.notify();
    }

    /// Downloads the selection: one file as itself, anything else (folders, several items) as
    /// one zip per folder they are in, written by the server while it is sent. The browser's
    /// download list shows how far each got and can cancel it.
    fn download(&mut self) {
        let Some(window) = web_sys::window() else {
            return;
        };
        let pane = &self.tabs[self.tab].panes[self.active];
        let mut folders: Vec<(String, Vec<&Entry>)> = vec![];
        for entry in pane
            .listing
            .entries
            .iter()
            .filter(|entry| pane.selected.contains(&entry.path))
        {
            let folder = parent(&entry.path);
            match folders.iter_mut().find(|(path, _)| *path == folder) {
                Some((_, entries)) => entries.push(entry),
                None => folders.push((folder, vec![entry])),
            }
        }
        let encode = |text: &str| {
            js_sys::encode_uri_component(text)
                .as_string()
                .unwrap_or_default()
        };
        let mut urls = vec![];
        for (folder, entries) in folders {
            if let [entry] = entries.as_slice()
                && !entry.directory
            {
                urls.push(format!("/api/file?path={}", encode(&entry.path)));
                continue;
            }
            let mut url = format!("/api/zip?folder={}", encode(&folder));
            for entry in entries {
                url.push_str("&name=");
                url.push_str(&encode(&entry.name));
            }
            urls.push(url);
        }
        // Proxies in front of the server refuse much longer addresses.
        if urls.iter().any(|url| url.len() > 8000) {
            self.message =
                "Too many items to download at once; download the folder they are in".into();
            return;
        }
        for url in urls {
            let _ = window.open_with_url_and_target(&url, "_blank");
        }
    }

    fn prompt(&mut self, action: &str, cx: &mut Context<Self>) {
        let Some(window) = web_sys::window() else {
            return;
        };
        let pane = &self.tabs[self.tab].panes[self.active];
        let selected = self.selected();
        let old = selected
            .first()
            .map_or("", |p| p.rsplit('/').next().unwrap_or(""));
        let label = if action == "mkdir" {
            "New folder name"
        } else {
            "New name"
        };
        let Ok(Some(name)) = window
            .prompt_with_message_and_default(label, if action == "rename" { old } else { "" })
        else {
            return;
        };
        if name.is_empty() {
            return;
        }
        let operation = if action == "mkdir" {
            Operation::Mkdir {
                path: format!("{}/{}", pane.listing.path.trim_end_matches('/'), name),
            }
        } else if selected.len() > 1 {
            let entries: Vec<_> = pane
                .listing
                .entries
                .iter()
                .filter(|entry| pane.selected.contains(&entry.path))
                .collect();
            let exts: Vec<String> = entries
                .iter()
                .map(|entry| {
                    if entry.directory {
                        String::new()
                    } else {
                        entry
                            .name
                            .rsplit_once('.')
                            .filter(|(stem, _)| !stem.is_empty())
                            .map_or(String::new(), |(_, ext)| format!(".{ext}"))
                    }
                })
                .collect();
            let stem = std::path::Path::new(&name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&name);
            let refs: Vec<_> = exts.iter().map(String::as_str).collect();
            Operation::RenameMany {
                items: entries
                    .iter()
                    .zip(arke_types::names::batch_names(stem, &refs))
                    .filter(|(entry, name)| entry.name.as_ref() != name)
                    .map(|(entry, name)| (entry.path.clone(), name))
                    .collect(),
            }
        } else if let Some(path) = selected.first() {
            Operation::Rename {
                path: path.clone(),
                name,
            }
        } else {
            return;
        };
        self.operate(operation, cx);
    }

    fn row_view(
        &self,
        tab: usize,
        index: usize,
        row: usize,
        item: &Entry,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let item = item.clone();
        let open_item = item.clone();

        let pane = &self.tabs[tab].panes[index];
        let search_result = self.indexed
            || pane.recursive
            || pane.search_input.read(cx).text().contains("content:");
        let chosen = pane.selected.contains(&item.path);
        let muted = |text: String| {
            div()
                .px(theme::s_8())
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(theme::text_muted())
                .child(text)
        };
        div()
            .id(("file", row))
            .w_full()
            .h(theme::h_row())
            .px(theme::list_inset())
            .py(theme::row_wash_inset())
            .cursor_pointer()
            .child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .pl(theme::s_8())
                    .rounded(theme::r_row())
                    .when(chosen, |row| row.bg(theme::selection()))
                    .when(!chosen, |row| row.hover(|row| row.bg(theme::wash())))
                    .child(chrome::kind_icon(item.category, theme::icon()))
                    .child(
                        chrome::name_column(div())
                            .px(theme::s_8())
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(item.name.to_string()),
                            )
                            .when(search_result, |view| {
                                view.child(
                                    div()
                                        .text_size(theme::fs_11())
                                        .text_color(theme::text_subtle())
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(item.path.clone()),
                                )
                            }),
                    )
                    .when(!self.compact(), |row| {
                        row.child(
                            muted(item.modified.map_or_else(String::new, chrome::format_time))
                                .w(theme::col_modified()),
                        )
                    })
                    .child(
                        muted(if item.directory {
                            String::new()
                        } else {
                            chrome::format_size(item.size)
                        })
                        .w(theme::col_size())
                        .flex()
                        .justify_end(),
                    )
                    .when(!self.compact(), |row| {
                        row.child(muted(chrome::type_label(&item)).w(theme::col_type()))
                    })
                    .child(div().flex_1()),
            )
            .map(|row| Self::file_dnd(row, self.drag_payload(index, &item), &item, cx))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event, window, cx| {
                    this.item_menu(index, &item, event, window, cx);
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.click_row(tab, index, row, &open_item, event, window, cx);
            }))
    }

    /// A click on row `row` of pane `index`: opens it on a double click, else selects it as
    /// the modifiers say.
    fn click_row(
        &mut self,
        tab: usize,
        index: usize,
        row: usize,
        item: &Entry,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        self.active = index;
        if event.click_count() == 2 {
            self.open(item.clone(), cx);
            return;
        }
        let pane = &mut self.tabs[tab].panes[index];
        let entries = &pane.listing.entries;
        let modifiers = event.modifiers();
        if modifiers.shift {
            pane.selected
                .extend_to(entries, row, modifiers.control || modifiers.platform);
        } else if modifiers.control || modifiers.platform {
            pane.selected.toggle(entries, row);
        } else {
            pane.selected.select_only(entries, row);
        }
        cx.notify();
    }

    fn pane_view(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = &self.tabs[self.tab].panes[index];
        let listing = Rc::clone(&pane.listing);
        let tab = self.tab;
        let details = self.preferences.view.mode == arke_protocol::ViewMode::Details;
        let home = listing.path == HOME;
        div()
            .id(("pane", index))
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(index == 1, |pane| {
                pane.border_l_1().border_color(theme::line())
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.active = index;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event, window, cx| {
                    this.folder_menu(index, event, window, cx);
                }),
            )
            .on_drop(
                cx.listener(move |this, dragged: &dnd::DraggedFiles, window, cx| {
                    let destination = this.tabs[this.tab].panes[index].listing.path.clone();
                    if destination != HOME {
                        this.drop_files(dragged, destination, window, cx);
                    }
                }),
            )
            .child(self.pane_bar(index, window, cx))
            .when(home, |pane| pane.child(self.home_view(index, cx)))
            .when(details && !home, |pane| pane.child(self.column_header(cx)))
            .when(!home, |view| {
                view.child(match self.preferences.view.mode {
                    arke_protocol::ViewMode::Photos => {
                        self.photo_view(index, window, cx).into_any_element()
                    }
                    arke_protocol::ViewMode::Icons => {
                        self.grid_view(index, window, cx).into_any_element()
                    }
                    arke_protocol::ViewMode::Columns => {
                        self.columns_view(index, cx).into_any_element()
                    }
                    arke_protocol::ViewMode::Details => uniform_list(
                        ("files", index),
                        listing.entries.len(),
                        cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|row| {
                                    this.row_view(tab, index, row, &listing.entries[row], cx)
                                })
                                .collect()
                        }),
                    )
                    .track_scroll(&pane.scroll)
                    .flex_1()
                    .into_any_element(),
                })
            })
            .when(!home, |pane| pane.child(self.status_line(index)))
    }

    fn copy(&mut self, moving: bool, cx: &mut Context<Self>) {
        if !moving
            && let Some(preview) = &self.preview
            && preview.update(cx, |preview, cx| preview.copy_selected(cx))
        {
            return;
        }
        self.clipboard = Some((self.selected(), moving));
        cx.notify();
    }
    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some((paths, moving)) = self.clipboard.clone() {
            let destination = self.tabs[self.tab].panes[self.active].listing.path.clone();
            self.operate(
                if moving {
                    Operation::Move { paths, destination }
                } else {
                    Operation::Copy { paths, destination }
                },
                cx,
            );
        }
    }
    fn recycle(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected();
        let message = if selected.iter().any(|path| path.starts_with("remote://")) {
            "Permanently delete selected remote items? This cannot be undone."
        } else {
            "Move selected items to the server's recycle bin?"
        };
        if !selected.is_empty()
            && web_sys::window().and_then(|window| window.confirm_with_message(message).ok())
                == Some(true)
        {
            self.operate(
                Operation::Recycle {
                    paths: self.selected(),
                },
                cx,
            );
        }
    }
    fn preview_selected(&mut self, cx: &mut Context<Self>) {
        let pane = &self.tabs[self.tab].panes[self.active];
        if let Some(item) = pane
            .listing
            .entries
            .iter()
            .find(|item| pane.selected.contains(&item.path))
            .cloned()
        {
            self.open(item, cx);
        }
    }
    /// The panels open over the list: settings, tools, jobs, properties, connections, conflicts.
    fn open_panels(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        // As tall as the tallest sheet (the connections'), so none spills over the files.
        div()
            .flex()
            .flex_col()
            .flex_none()
            .max_h((window.bounds().size.height * 0.6).min(px(560.)))
            .overflow_hidden()
            .when(self.panel == Some(Panel::View), |view| {
                view.child(self.view_panel(cx))
            })
            .when(self.panel == Some(Panel::Shelf), |view| {
                view.child(self.shelf_panel(cx))
            })
            .when(self.panel == Some(Panel::Jobs), |view| {
                view.child(self.history_panel(cx))
            })
            .when(self.panel == Some(Panel::RecycleBin), |view| {
                view.child(self.recycle_bin_panel(cx))
            })
            .when_some(self.properties.as_ref(), |view, properties| {
                view.child(Self::properties_panel(properties, cx))
            })
            .children(self.password_view(window, cx))
            .when_some(self.connections.clone(), gpui::ParentElement::child)
            .when_some(self.conflicts.clone(), gpui::ParentElement::child)
    }

    fn preview_view(
        panel: Entity<crate::preview::PreviewPane>,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id("preview")
            .flex()
            .flex_col()
            .flex_none()
            .map(|view| {
                if narrow {
                    view.h(px(420.)).border_t_1()
                } else {
                    view.w(px(420.)).h_full().border_l_1()
                }
            })
            .border_color(theme::line())
            .overflow_y_scroll()
            .p(theme::s_16())
            .gap(theme::s_8())
            .child(
                div().flex().justify_end().child(
                    arke_ui::components::IconButton::new(
                        "close-preview",
                        Icon::Close,
                        "Close preview",
                    )
                    .size(arke_ui::components::IconButtonSize::Medium)
                    .tooltip(chrome::tip("Close preview (Esc)"))
                    .on_click(cx.listener(|this, _, _, cx| this.close_preview(cx))),
                ),
            )
            .child(panel)
    }

    fn show_connections(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.connections.is_some() {
            self.connections = None;
            self.connection_events = None;
            cx.notify();
            return;
        }
        self.close_preview(cx);
        let remote = Rc::clone(&self.remote);
        let panel = cx.new(|cx| crate::connections::ConnectionPanel::new(remote, window, cx));
        self.connection_events = Some(cx.subscribe(
            &panel,
            |this, _, event: &crate::connections::ConnectionEvent, cx| {
                if let crate::connections::ConnectionEvent::Opened(connection) = event {
                    this.name_remotes(std::slice::from_ref(connection));
                    this.navigate(connection.path.clone(), true, cx);
                }
                this.connections = None;
                this.connection_events = None;
                cx.notify();
            },
        ));
        self.connections = Some(panel);
        cx.notify();
    }

    /// The newest `count` jobs, or with `running` only those still queued or running: a line
    /// each with what it does, how far it got, and Undo, Redo or Cancel.
    fn job_views(&self, count: usize, running: bool, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        self.jobs
            .iter()
            .rev()
            .filter(|job| !running || matches!(job.state, JobState::Queued | JobState::Running))
            .take(count)
            .map(|job| {
                let id = job.id;
                let active = matches!(job.state, JobState::Queued | JobState::Running);
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "a progress bar's fraction needs no exact count"
                )]
                let fraction = if job.total == 0 {
                    0.
                } else {
                    (job.done as f32 / job.total as f32).clamp(0., 1.)
                };
                let state = match job.state {
                    JobState::Queued => "Waiting".to_owned(),
                    JobState::Running => format!("{} of {}", job.done, job.total),
                    _ => job
                        .error
                        .clone()
                        .unwrap_or_else(|| format!("{:?}", job.state)),
                };
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(theme::s_8())
                    .px(theme::list_inset())
                    .py(theme::s_4())
                    .text_size(theme::fs_13())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(job.label.clone()),
                    )
                    .when(active, |row| row.child(progress_bar(fraction)))
                    .child(
                        div()
                            .flex_none()
                            .text_color(if job.error.is_some() {
                                theme::danger()
                            } else {
                                theme::text_muted()
                            })
                            .child(state),
                    )
                    .when(job.can_redo, |row| {
                        row.child(
                            Button::new(("redo", id), "Redo")
                                .variant(ButtonVariant::Subtle)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.operate(Operation::Redo { job: id }, cx);
                                })),
                        )
                    })
                    .when(job.can_undo, |row| {
                        row.child(
                            Button::new(("undo", id), "Undo")
                                .variant(ButtonVariant::Subtle)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.operate(Operation::Undo { job: id }, cx);
                                })),
                        )
                    })
                    .when(active, |row| {
                        row.child(
                            Button::new(("cancel", id), "Cancel")
                                .variant(ButtonVariant::Subtle)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let remote = Rc::clone(&this.remote);
                                    cx.spawn(async move |_, _| {
                                        let _ =
                                            remote.execute(Command::CancelJob { job: id }).await;
                                    })
                                    .detach();
                                })),
                        )
                    })
            })
            .collect()
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal_key(event, window, cx) {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        // Keys the terminal didn't take (paste, text) are the shell's, not the file list's.
        if self.terminal_focused(window, cx) {
            return;
        }
        if self.context_menu.is_some() {
            if event.keystroke.key == "escape" {
                self.context_menu = None;
                cx.notify();
            }
            return;
        }
        if let Some(panel) = self.conflicts.as_ref() {
            if event.keystroke.key == "escape" {
                panel.update(cx, |panel, cx| panel.submit(false, cx));
            }
            return;
        }
        if self.connections.is_some() {
            if event.keystroke.key == "escape" {
                self.connections = None;
                self.connection_events = None;
                window.focus(&self.focus, cx);
                cx.notify();
            }
            return;
        }
        if self.workspace_key(event, window, cx) {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        let pane = &self.tabs[self.tab].panes[self.active];
        if pane.path_input.read(cx).focus_handle(cx).is_focused(window)
            || pane
                .search_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            return;
        }
        if !self.file_key(event, window, cx) {
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
    }
}

impl Browser {
    /// Remembers the names of saved locations, for tabs and the path bar.
    fn name_remotes(&mut self, connections: &[arke_protocol::Connection]) {
        for connection in connections {
            if let Some(root) = connection
                .path
                .strip_prefix("remote://")
                .and_then(|rest| rest.split('/').find(|part| !part.is_empty()))
            {
                self.remote_names
                    .insert(root.to_owned(), connection.label.clone());
            }
        }
    }

    /// Asks the service for the saved locations' names.
    fn load_remote_names(&self, cx: &mut Context<Self>) {
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            let reply = remote
                .execute(Command::Remote(arke_protocol::RemoteCommand::List))
                .await;
            if let Ok(Reply::Connections(connections)) = reply {
                let _ = this.update(cx, |this, cx| {
                    this.name_remotes(&connections);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The name of a folder for a tab or a breadcrumb: a saved location's own name for its root.
    fn folder_name(&self, path: &str) -> String {
        if path == HOME {
            return "Home".into();
        }
        let name = chrome::leaf(path);
        let root = path
            .strip_prefix("remote://")
            .map(|rest| rest.trim_end_matches('/'));
        match root {
            Some(root) if !root.contains('/') => {
                self.remote_names.get(root).cloned().unwrap_or(name)
            }
            _ => name,
        }
    }
}

/// A thin bar filled to `fraction` (0 to 1) in the accent.
fn progress_bar(fraction: f32) -> gpui::Div {
    div()
        .w(px(120.))
        .h(px(4.))
        .flex_none()
        .rounded_full()
        .bg(theme::wash_strong())
        .child(
            div()
                .h_full()
                .w(px(120. * fraction))
                .rounded_full()
                .bg(theme::signal()),
        )
}

/// Whether the sidebar drawer of a narrow window is pulled out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Drawer {
    Closed,
    Open,
}

impl Browser {
    /// Too narrow for the date and type columns.
    fn compact(&self) -> bool {
        self.width < px(560.)
    }
}

impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The path box goes back to the folders once it loses the keyboard.
        for pane in &mut self.tabs[self.tab].panes {
            if pane.editing_path && !pane.path_input.read(cx).focus_handle(cx).is_focused(window) {
                pane.editing_path = false;
            }
        }
        let narrow = window.bounds().size.width < px(800.);
        self.width = window.bounds().size.width;
        let split = self.tabs[self.tab].split;
        let mut panes = div()
            .flex()
            .when(narrow, gpui::Styled::flex_col)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(self.pane_view(0, window, cx));
        if split {
            panes = panes.child(self.pane_view(1, window, cx));
        }
        let content = div()
            .flex()
            .when(narrow, gpui::Styled::flex_col)
            .flex_1()
            .min_h_0()
            .child(panes)
            .when_some(self.preview.clone(), |view, panel| {
                view.child(Self::preview_view(panel, narrow, cx))
            });
        let open_panels = self.open_panels(window, cx);
        let gap = theme::paper_gap();
        let paper = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .mr(gap)
            .mb(gap)
            .when(narrow, |paper| paper.ml(gap))
            .rounded(theme::r_paper())
            .bg(theme::paper())
            .border_1()
            .border_color(theme::line())
            .overflow_hidden()
            .child(open_panels)
            .child(content)
            .when_some(
                self.terminal
                    .as_ref()
                    .filter(|dock| dock.shown)
                    .map(|dock| dock.panel.clone()),
                gpui::ParentElement::child,
            )
            .when(!self.message.is_empty(), |paper| {
                paper.child(
                    div()
                        .flex_none()
                        .px(theme::list_inset())
                        .py(theme::s_6())
                        .border_t_1()
                        .border_color(theme::line())
                        .text_size(theme::fs_13())
                        .text_color(theme::text_muted())
                        .child(self.message.clone()),
                )
            })
            .children(self.job_views(4, true, cx))
            .children(self.upload_views(cx));
        let drawer = narrow && self.drawer == Drawer::Open;
        div()
            .size_full()
            .relative()
            .flex()
            .bg(theme::frame())
            .text_color(theme::text())
            .text_size(theme::fs_14())
            .font_family(theme::default_ui_font())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .when(!narrow, |view| view.child(self.sidebar(cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.top_bar(window, cx))
                    .child(paper),
            )
            .when(drawer, |view| view.child(self.drawer_view(cx)))
            .when(self.panel == Some(Panel::Tools), |view| {
                view.child(gpui::deferred(
                    gpui::anchored()
                        .position(self.menu_at + gpui::point(px(16.), px(18.)))
                        .anchor(gpui::Anchor::TopRight)
                        .snap_to_window_with_margin(px(8.))
                        .child(self.tools_menu(cx)),
                ))
            })
            .children(self.context_menu_view(cx))
    }
}

/// Start GPUI on its browser backend; JavaScript only loads the generated WASM module.
#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
    let platform = Rc::new(gpui_web::WebPlatform::new_with_backend_and_font_fallback(
        false,
        gpui_web::WebBackendPreference::Auto,
        gpui_web::CanvasFontFallback::EmojiAndCjk,
    ));
    Application::with_platform(platform)
        .with_assets(Assets)
        .run(|cx| {
            if let Err(error) = cx.text_system().add_fonts(vec![
                Cow::Borrowed(include_bytes!("../assets/fonts/NotoSans-Regular.ttf")),
                Cow::Borrowed(include_bytes!("../assets/fonts/NotoSans-Bold.ttf")),
                Cow::Borrowed(include_bytes!("../assets/fonts/NotoSans-Italic.ttf")),
                Cow::Borrowed(include_bytes!("../assets/fonts/NotoSans-BoldItalic.ttf")),
                Cow::Borrowed(include_bytes!("../assets/fonts/NotoSansMono-Regular.ttf")),
            ]) {
                web_sys::console::error_1(&JsValue::from_str(&error.to_string()));
                return;
            }
            theme::set_system_fonts(Some("Noto Sans"), Some("Noto Sans Mono"));
            text_input::bind_keys(cx);
            let options = WindowOptions {
                titlebar: None,
                ..Default::default()
            };
            if let Err(error) =
                cx.open_window(options, |window, cx| cx.new(|cx| Browser::new(window, cx)))
            {
                web_sys::console::error_1(&JsValue::from_str(&error.to_string()));
            }
        });
}
