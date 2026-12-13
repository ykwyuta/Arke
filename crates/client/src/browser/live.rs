//! Native watch handles follow pane lifetimes; one status call updates every open tab.
use super::*;
impl Browser {
    pub(super) fn watch(&mut self, tab: usize, pane: usize, path: String, cx: &mut Context<Self>) {
        let state = &mut self.tabs[tab].panes[pane];
        if state.watch_path == path {
            return;
        }
        let old = state.watch.take();
        state.watch_path.clone_from(&path);
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |this, cx| {
            if let Some(old) = old {
                let _ = remote.execute(Command::Unwatch { watch: old.id }).await;
            }
            if path.starts_with("remote://") {
                return;
            }
            let Ok(Reply::Watches(watches)) =
                remote.execute(Command::Watch { path: path.clone() }).await
            else {
                return;
            };
            for watch in watches {
                let id = watch.id;
                let kept = this
                    .update(cx, |this, _| {
                        if let Some(state) = this.tabs.get_mut(tab).map(|tab| &mut tab.panes[pane])
                            && state.watch_path == path
                        {
                            state.watch = Some(watch);
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !kept {
                    let _ = remote.execute(Command::Unwatch { watch: id }).await;
                }
            }
        })
        .detach();
    }
    pub(super) fn release_watches(&self, cx: &mut Context<Self>) {
        let ids: Vec<_> = self
            .tabs
            .iter()
            .flat_map(|tab| tab.panes.iter())
            .filter_map(|pane| pane.watch.as_ref().map(|w| w.id))
            .collect();
        let remote = Rc::clone(&self.remote);
        cx.spawn(async move |_, _| {
            for watch in ids {
                let _ = remote.execute(Command::Unwatch { watch }).await;
            }
        })
        .detach();
    }
    pub(super) fn changed(
        &mut self,
        watches: Vec<arke_protocol::WatchStatus>,
        cx: &mut Context<Self>,
    ) {
        let mut reload = Vec::new();
        for (tab, state) in self.tabs.iter_mut().enumerate() {
            for (pane, state) in state.panes.iter_mut().enumerate() {
                if let Some(current) = &mut state.watch {
                    if let Some(next) = watches.iter().find(|w| w.id == current.id) {
                        if next.version != current.version {
                            current.version = next.version;
                            reload.push((tab, pane));
                        }
                    } else {
                        state.watch = None;
                        state.watch_path.clear();
                        reload.push((tab, pane));
                    }
                }
            }
        }
        if !reload.is_empty() {
            self.thumbnails.clear();
            self.thumbnail_generation += 1;
        }
        for (tab, pane) in reload {
            self.load(tab, pane, cx);
        }
    }
}
