//! Read only the chats listed in the overview, off the render thread.
use super::*;
use fastvibe_core::repository::SessionOutputs;

pub(super) struct Facts {
    revision: (u64, OverviewStatus),
    pub outputs: SessionOutputs,
    pub files: Vec<PathBuf>,
}

#[derive(Default)]
pub(in crate::ui) struct OverviewData {
    pub(super) rows: HashMap<Uuid, Facts>,
    load: Option<Task<()>>,
    clock: Option<Task<()>>,
}

impl App {
    pub(in crate::ui) fn sync_overview(&mut self, cx: &mut Context<Self>) {
        if self.page != Some(WorkspacePage::Overview) {
            self.workspace.overview_data = OverviewData::default();
            return;
        }
        let timeline = self.workspace.overview.view == OverviewView::Timeline;
        let data = &mut self.workspace.overview_data;
        if !timeline {
            data.clock = None;
        } else if data.clock.is_none() {
            // Redraw on the next minute boundary even if every turn has ended.
            let wait = Duration::from_millis(60_000 - now_ms() % 60_000);
            data.clock = Some(cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(wait).await;
                let _ = weak.update(cx, |this, cx| {
                    this.workspace.overview_data.clock = None;
                    cx.notify();
                });
            }));
        }
        if data.load.is_some() || self.workspace.error.is_some() {
            return;
        }
        let wanted: HashMap<_, _> = self
            .overview_sessions()
            .into_iter()
            .map(|r| (r.session.id, (r.session.updated_ms, r.status)))
            .collect();
        let data = &mut self.workspace.overview_data;
        data.rows.retain(|id, _| wanted.contains_key(id));
        let dirty: Vec<_> = wanted
            .into_iter()
            .filter(|(id, revision)| data.rows.get(id).is_none_or(|f| f.revision != *revision))
            .collect();
        if dirty.is_empty() {
            return;
        }
        // Coalesce streaming revisions, but read newly listed or settled chats immediately.
        let streaming = dirty.iter().all(|(id, (_, status))| {
            *status == OverviewStatus::Running && data.rows.contains_key(id)
        });
        data.load = Some(cx.spawn(async move |weak, cx| {
            if streaming {
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
            let result = cx
                .background_spawn(async move {
                    let db = Repository::open_reader(data_path())?;
                    dirty
                        .into_iter()
                        .map(|(id, revision)| {
                            let outputs = db.session_outputs(id)?;
                            let files = outputs.live_artifacts().cloned().collect();
                            Ok((
                                id,
                                Facts {
                                    revision,
                                    outputs,
                                    files,
                                },
                            ))
                        })
                        .collect::<anyhow::Result<Vec<_>>>()
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.page == Some(WorkspacePage::Overview) {
                    match result {
                        Ok(rows) => this.workspace.overview_data.rows.extend(rows),
                        Err(error) => this.workspace.error = Some(error.to_string()),
                    }
                    this.workspace.overview_data.load = None;
                    cx.notify();
                }
            });
        }));
    }
}
