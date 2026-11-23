use super::*;
use crate::ui::environment::GitWatchTarget;

impl App {
    pub(super) fn sync_git_watches(
        &mut self,
        shown: HashSet<GitWatchTarget>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = &mut self.panes.workspace else {
            return;
        };
        ws.git_watches.retain(|dir, _| shown.contains(dir));
        for dir in shown {
            ws.git_watches.entry(dir.clone()).or_insert_with(|| {
                cx.spawn_in(w, async move |host, cx| {
                    let pool = cx.background_executor().clone();
                    loop {
                        let target = dir.clone();
                        if let Ok(watch) = pool.spawn(async move { target.open() }).await {
                            // Read once after subscribing to capture writes made during setup.
                            loop {
                                if host
                                    .update_in(cx, |app, w, cx| {
                                        app.git_metadata_changed(&dir, w, cx)
                                    })
                                    .is_err()
                                {
                                    return;
                                }
                                if !watch.changed(|delay| pool.timer(delay)).await {
                                    break;
                                }
                            }
                        }
                        pool.timer(Duration::from_secs(5)).await;
                    }
                })
            });
        }
    }

    fn git_metadata_changed(
        &mut self,
        dir: &GitWatchTarget,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = &self.panes.workspace else {
            return;
        };
        if self.page.is_some() || !w.is_visible() {
            return;
        }
        let host_visible = ws.visible.contains(&Uuid::nil());
        let peers: Vec<_> = ws
            .visible
            .iter()
            .filter_map(|slot| ws.peers.get(slot).cloned())
            .collect();
        if host_visible {
            self.refresh_watched_git(dir, w, cx);
        }
        for peer in peers {
            peer.update(cx, |pane, cx| pane.refresh_watched_git(dir, w, cx));
        }
    }

    fn refresh_watched_git(
        &mut self,
        dir: &GitWatchTarget,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.worktree_watch_target() != Some(dir) {
            return;
        }
        self.refresh_worktree(w, cx);
        if let Some(panel) = &self.branch_panel
            && panel.read(cx).matches(self)
        {
            panel.update(cx, |menu, cx| menu.refresh(cx));
        }
        if self.inspector_open && self.inspector_tab == InspectorTab::Changes {
            self.refresh_workbench(cx);
        }
    }
}
