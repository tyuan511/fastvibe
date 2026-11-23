//! The PRs recorded by a conversation and its checked-out branch.
use super::*;
use crate::ui::header::pull_request::{card as detail_card, state_style};
use fastvibe_core::{
    Session,
    repository::{GitHubReference, SessionPullRequests},
    worktree::github::{CheckOutcome, PullRequest, PullRequestRead, PullRequestState},
};
use gpui_kit::component::FocusableExt;

pub(super) const LISTED: usize = 8;

#[derive(Default)]
pub(in crate::ui) struct State {
    visible: HashMap<Uuid, PathBuf>,
    records: HashMap<Uuid, Record>,
    load: Option<Task<()>>,
}

struct Record {
    directory: PathBuf,
    repository: Option<SharedString>,
    requests: SessionPullRequests,
}

impl State {
    pub(in crate::ui) fn invalidate(&mut self, session: Uuid) {
        self.visible.remove(&session);
        self.records.remove(&session);
        // Invalidate an in-flight read so it cannot restore the previous receipt list.
        self.load = None;
    }

    fn show(&mut self, visible: HashMap<Uuid, PathBuf>, cx: &mut Context<App>) {
        if self.visible == visible && (self.load.is_some() || self.records.len() == visible.len()) {
            return;
        }
        self.visible = visible;
        self.records
            .retain(|session, record| self.visible.get(session) == Some(&record.directory));
        let missing = self
            .visible
            .iter()
            .filter(|(id, _)| !self.records.contains_key(id))
            .map(|(id, directory)| (*id, directory.clone()))
            .collect::<Vec<_>>();
        self.load = None;
        if missing.is_empty() {
            return;
        }
        let work = cx.background_spawn(async move {
            let database = Repository::open_reader(data_path()).ok();
            let mut repos = HashMap::new();
            missing
                .into_iter()
                .map(|(id, directory)| {
                    let requests = database
                        .as_ref()
                        .and_then(|db| db.session_pull_requests(id, &directory).ok())
                        .unwrap_or_default();
                    let repository = repos
                        .entry(directory.clone())
                        .or_insert_with(|| {
                            fastvibe_core::worktree::sync::project_github_repository(&directory)
                                .map(SharedString::from)
                        })
                        .clone();
                    (
                        id,
                        Record {
                            directory,
                            repository,
                            requests,
                        },
                    )
                })
                .collect::<Vec<_>>()
        });
        self.load = Some(cx.spawn(async move |app, cx| {
            let loaded = work.await;
            let _ = app.update(cx, |app, cx| {
                let state = &mut app.sidebar_pull_requests;
                for (id, record) in loaded {
                    if state.visible.get(&id) == Some(&record.directory) {
                        state.records.insert(id, record);
                    }
                }
                state.load = None;
                cx.notify();
            });
        }));
    }
}

#[derive(Clone)]
pub(super) struct Item {
    pub(super) reference: GitHubReference,
    state: Option<PullRequestState>,
    title: String,
    failing: bool,
}

impl App {
    pub(super) fn sync_sidebar_pull_requests(
        &mut self,
        visible: HashSet<Uuid>,
        cx: &mut Context<Self>,
    ) {
        let visible = self
            .controller
            .snapshot
            .sessions
            .iter()
            .filter(|session| visible.contains(&session.id))
            .map(|session| (session.id, session.working_directory.clone()))
            .collect();
        self.sidebar_pull_requests.show(visible, cx);
    }

    pub(super) fn sidebar_prs(&self, session: &Session, cx: &Context<Self>) -> Vec<Item> {
        let store = self.panes.pull_requests.read(cx);
        let record = self
            .sidebar_pull_requests
            .records
            .get(&session.id)
            .filter(|record| record.directory == session.working_directory);
        let peers = || std::iter::once(self).chain(self.panes.peers().map(|pane| pane.read(cx)));
        let pane = peers().find(|pane| pane.controller.snapshot.active_session == Some(session.id));
        let in_view = pane.and_then(App::pull_request_target);
        let current = in_view
            .and_then(|target| store.entry(target))
            .and_then(|entry| match &entry.read {
                Some(PullRequestRead::Found(pr)) => GitHubReference::parse(&pr.url),
                _ => None,
            });
        let branch_pr = current.or_else(|| {
            let live_tree = pane.and_then(App::current_worktree);
            let branch = match live_tree {
                Some(tree) => tree.branch.as_deref(),
                None => record
                    .and_then(|record| record.requests.branch.as_deref())
                    .or_else(|| session.checkout.as_ref().map(|tree| tree.branch.as_str())),
            }?;
            let repository = in_view
                .or_else(|| {
                    peers().find_map(|pane| {
                        (pane.working_directory() == Some(session.working_directory.as_path()))
                            .then(|| pane.pull_request_target())
                            .flatten()
                    })
                })
                .map(|target| SharedString::from(target.repository()))
                .or_else(|| record.and_then(|record| record.repository.clone()))
                .or_else(|| {
                    peers().find_map(|pane| {
                        (pane.controller.snapshot.active_project == Some(session.project_id))
                            .then(|| pane.project_github_repository())
                            .flatten()
                    })
                })?;
            store
                .for_branch(&repository, branch)
                .map(|pr| pr.reference.clone())
        });
        let mut seen = HashSet::new();
        record
            .into_iter()
            .flat_map(|record| record.requests.opened.iter().cloned())
            .chain(branch_pr)
            .filter(|reference| seen.insert(reference.url().to_ascii_lowercase()))
            .map(|reference| {
                let detail = store.detail(&reference);
                let listed = store.listed(&reference);
                let state = detail
                    .map(|pr| pr.state)
                    .or_else(|| listed.map(|pr| pr.state));
                let title = detail
                    .map(|pr| pr.title.clone())
                    .or_else(|| listed.map(|pr| pr.title.clone()))
                    .unwrap_or_default();
                let failing = detail.map_or_else(
                    || listed.is_some_and(|pr| pr.failing),
                    |pr| pr.state.is_live() && pr.check_outcome() == Some(CheckOutcome::Failed),
                );
                Item {
                    reference,
                    state,
                    title,
                    failing,
                }
            })
            .collect()
    }
}

pub(super) fn menu(mut menu: PopupMenu, items: &[Item]) -> PopupMenu {
    for item in items.iter().take(LISTED) {
        let url = item.reference.url();
        let label = format!("{}#{}", item.reference.repo, item.reference.number);
        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| cx.open_url(&url)));
    }
    menu
}

pub(super) fn label(items: &[Item]) -> String {
    let failed = items.iter().filter(|item| item.failing).count();
    if failed == 0 {
        format!("{} 个拉取请求", items.len())
    } else {
        format!("{} 个拉取请求，{failed} 个检查未通过", items.len())
    }
}

fn style(item: Option<PullRequestState>, cx: &gpui_kit::App) -> (&'static str, Hsla) {
    item.map(|state| {
        let (_, icon, color) = state_style(state, cx);
        (icon, color)
    })
    .unwrap_or((
        "icons/hugeicons/pull-request.svg",
        cx.theme().muted_foreground,
    ))
}

pub(super) fn badge(items: &[Item], cx: &gpui_kit::App) -> Stateful<Div> {
    let state = [
        PullRequestState::Open,
        PullRequestState::Draft,
        PullRequestState::Merged,
        PullRequestState::Closed,
    ]
    .into_iter()
    .find(|state| items.iter().any(|item| item.state == Some(*state)));
    let (icon, tone) = style(state, cx);
    let theme = cx.theme();
    div()
        .id("sidebar-pr-badge")
        .h(px(20.))
        .px(px(3.))
        .gap(px(3.))
        .rounded(crate::ui::tokens::RADIUS_SM)
        .flex()
        .flex_none()
        .items_center()
        .text_size(px(12.))
        .font_features(tabular_numbers())
        .text_color(theme.muted_foreground)
        .role(accesskit::Role::Image)
        .aria_label(label(items))
        .hover(|style| style.bg(theme.sidebar_accent))
        .child(
            div()
                .relative()
                .size(px(13.))
                .child(
                    app_icon(icon)
                        .size(crate::ui::tokens::ICON_SM)
                        .text_color(tone),
                )
                .when(items.iter().any(|item| item.failing), |icon| {
                    icon.child(
                        div()
                            .absolute()
                            .top(px(-1.))
                            .right(px(-3.))
                            .size(px(8.))
                            .border(px(1.5))
                            .border_color(theme.sidebar)
                            .rounded_full()
                            .bg(theme.danger),
                    )
                }),
        )
        .when(items.len() > 1, |badge| {
            badge.child(items.len().to_string())
        })
}

pub(super) fn load_details(
    items: &[Item],
    store: &Entity<panes::PullRequests>,
    cx: &mut gpui_kit::App,
) {
    let references = items
        .iter()
        .take(LISTED)
        .map(|item| item.reference.clone())
        .collect::<Vec<_>>();
    if !references.is_empty() {
        store.update(cx, |store, cx| {
            for reference in references {
                store.load_detail(reference, cx);
            }
        });
    }
}

fn surface(w: &Window, cx: &gpui_kit::App) -> Div {
    let theme = cx.theme();
    div()
        .w(px(340.).min((w.viewport_size().width - px(16.)).max(px(0.))))
        .flex()
        .flex_col()
        .rounded(px(10.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .shadow(palette::card_shadow(cx))
}

pub(super) fn reference_card(
    item: &Item,
    store: &Entity<panes::PullRequests>,
    w: &Window,
    cx: &mut gpui_kit::App,
) -> Div {
    let body = surface(w, cx);
    if let Some(pr) = store.read(cx).detail_snapshot(&item.reference).cloned() {
        return body.child(detail_card(&pr, store, w, cx).w_full());
    }
    body.p(px(6.)).child(link(item, None, cx)).child(
        div()
            .px(px(8.))
            .pb(px(6.))
            .text_size(px(12.))
            .text_color(cx.theme().muted_foreground)
            .child(if store.read(cx).loading_detail(&item.reference) {
                "正在读取详情…"
            } else {
                "暂时无法读取详情"
            }),
    )
}

pub(super) fn list_card(
    items: &[Item],
    store: &panes::PullRequests,
    w: &Window,
    cx: &gpui_kit::App,
    mut wrap_row: impl FnMut(&GitHubReference, Button) -> Stateful<Div>,
) -> Div {
    let theme = cx.theme();
    let mut body = surface(w, cx).p(px(6.)).child(
        div()
            .px(px(8.))
            .pt(px(6.))
            .pb(px(4.))
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.muted_foreground)
            .child(label(items)),
    );
    for item in items.iter().take(LISTED) {
        body = body.child(wrap_row(
            &item.reference,
            link(item, store.detail(&item.reference), cx),
        ));
    }
    if items.len() > LISTED {
        body = body.child(
            div()
                .px(px(8.))
                .py(px(6.))
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child(format!("还有 {} 个拉取请求", items.len() - LISTED)),
        );
    }
    body
}

fn link(item: &Item, detail: Option<&PullRequest>, cx: &gpui_kit::App) -> Button {
    let theme = cx.theme();
    let (icon, tone) = style(detail.map(|pr| pr.state).or(item.state), cx);
    let title = detail
        .map_or(item.title.as_str(), |pr| pr.title.as_str())
        .to_owned();
    let at = detail.and_then(|pr| {
        if pr.state.is_live() {
            pr.created_ms
        } else {
            pr.settled_ms
        }
    });
    let reference = format!("{}#{}", item.reference.repo, item.reference.number);
    let url = item.reference.url();
    Button::new(SharedString::from(url.clone()))
        .focus_ring(false)
        .ghost()
        .compact()
        .h(px(32.))
        .px(px(8.))
        .min_w_0()
        .w_full()
        .rounded(tokens::RADIUS_LG)
        .accessibility_label(format!("{reference} {title}"))
        .child(
            tokens::button_row(tokens::TEXT_BODY, px(8.))
                .w_full()
                .child(app_icon(icon).size(tokens::ICON_SM).text_color(tone))
                .child(
                    div()
                        .flex_none()
                        .text_size(tokens::TEXT_CAPTION)
                        .text_color(theme.muted_foreground)
                        .font_features(tabular_numbers())
                        .child(reference),
                )
                .child(div().min_w_0().flex_1().truncate().child(title))
                .when_some(at, |row, at| {
                    row.child(
                        div()
                            .flex_none()
                            .text_size(tokens::TEXT_CAPTION)
                            .text_color(theme.muted_foreground)
                            .child(relative_time(at)),
                    )
                }),
        )
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            cx.open_url(&url);
        })
}
