use super::*;
use fastvibe_core::worktree::mentions::{ProjectPaths, project_paths};

type Inventory = Result<Arc<ProjectPaths>, String>;

/// Picker, draft and transcript share one file inventory per working directory.
#[derive(Default)]
pub(in crate::ui) struct ProjectIndex {
    last_settled: Option<Uuid>,
    origins: HashMap<Uuid, Option<PathBuf>>,
    directories: HashMap<PathBuf, (Option<Inventory>, Task<()>)>,
}

#[derive(Default, Clone)]
pub(in crate::ui::transcript) struct Files {
    pub root: Option<PathBuf>,
    pub paths: Option<Arc<ProjectPaths>>,
}
impl Files {
    pub(in crate::ui::transcript) fn for_run(
        owner: &WeakEntity<App>,
        run: Uuid,
        cx: &mut gpui_kit::App,
    ) -> Self {
        let Some(app) = owner.upgrade() else {
            return Self::default();
        };
        let index = app.read(cx).prompt_files.clone();
        index.update(cx, |index, cx| {
            index.files(run, app.read(cx), owner.clone(), cx)
        })
    }
}
impl PartialEq for Files {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
            && match (&self.paths, &other.paths) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

impl ProjectIndex {
    pub(in crate::ui) fn refresh_directory(&mut self, root: &Path) {
        if self
            .directories
            .get(root)
            .is_some_and(|(paths, _)| paths.is_some())
        {
            self.directories.remove(root);
        }
    }

    pub(in crate::ui) fn origin(&mut self, run: Uuid, app: &App) -> Option<PathBuf> {
        self.origins
            .entry(run)
            .or_insert_with(|| {
                app.controller
                    .repo
                    .run_directory(run)
                    .ok()
                    .flatten()
                    .or_else(|| app.working_directory().map(Path::to_owned))
            })
            .clone()
    }

    pub(in crate::ui::transcript) fn files(
        &mut self,
        run: Uuid,
        app: &App,
        owner: WeakEntity<App>,
        cx: &Context<Self>,
    ) -> Files {
        if let Some(last) = app.controller.view.as_ref().and_then(|v| v.runs.last())
            && last.view.state.is_some_and(RunState::is_terminal)
            && self.last_settled != Some(last.run_id)
        {
            self.last_settled = Some(last.run_id);
            self.directories.clear();
        }
        let Some(root) = self.origin(run, app) else {
            return Files::default();
        };
        let paths = self.directory(&root, owner, cx).and_then(Result::ok);
        Files {
            root: Some(root),
            paths,
        }
    }

    pub(in crate::ui) fn directory(
        &mut self,
        root: &Path,
        owner: WeakEntity<App>,
        cx: &Context<Self>,
    ) -> Option<Inventory> {
        let (paths, _) = self.directories.entry(root.into()).or_insert_with(|| {
            let path = root.to_owned();
            let read = cx.background_spawn(async move {
                project_paths(&path)
                    .map(Arc::new)
                    .map_err(|e| e.to_string())
            });
            let path = root.to_owned();
            let task = cx.spawn(async move |weak, cx| {
                let result = read.await;
                let _ = weak.update(cx, |index, _| {
                    if let Some((value, _)) = index.directories.get_mut(&path) {
                        *value = Some(result);
                    }
                });
                let _ = owner.update(cx, |app, cx| {
                    if app.working_directory() == Some(path.as_path()) {
                        app.draft_chips.invalidate();
                    }
                    app.scroller.update(cx, |s, cx| s.remeasure(cx));
                    cx.notify();
                });
            });
            (None, task)
        });
        paths.clone()
    }
}
