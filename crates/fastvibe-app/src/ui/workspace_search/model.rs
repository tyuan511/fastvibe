use super::*;
use crate::ui::settings::SettingsSection;
use fastvibe_app::presentation::outline::{OutlineId, OutlineQuery, fold_search_text};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Scope {
    #[default]
    All,
    Sessions,
    Conversations,
    Artifacts,
    Routines,
    Projects,
    Settings,
}

impl Scope {
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::Sessions,
        Self::Conversations,
        Self::Artifacts,
        Self::Routines,
        Self::Projects,
        Self::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Sessions => "会话",
            Self::Conversations => "对话",
            Self::Artifacts => "作品",
            Self::Routines => "例程",
            Self::Projects => "项目",
            Self::Settings => "设置",
        }
    }

    pub fn step(self, backwards: bool) -> Self {
        let offset = if backwards { Self::ALL.len() - 1 } else { 1 };
        Self::ALL[(self as usize + offset) % Self::ALL.len()]
    }
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Page(WorkspacePage),
    NewSession,
    AddProject,
    Settings,
    Shortcuts,
    Sidebar,
}

#[derive(Clone)]
pub(super) enum Destination {
    Session(Uuid),
    Conversation {
        session: Uuid,
        anchor: OutlineId,
        snippet: String,
    },
    Project(Uuid),
    Artifact(PathBuf),
    Routine(Uuid),
    Section(SettingsSection),
    Action(Action),
    Scope(Scope),
}

impl Destination {
    fn scope(&self) -> Option<Scope> {
        Some(match self {
            Self::Session(_) => Scope::Sessions,
            Self::Conversation { .. } => Scope::Conversations,
            Self::Project(_) => Scope::Projects,
            Self::Artifact(_) => Scope::Artifacts,
            Self::Routine(_) => Scope::Routines,
            Self::Section(_) => Scope::Settings,
            Self::Action(_) | Self::Scope(_) => return None,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) enum Mark {
    Icon(&'static str),
    Harness(HarnessId),
}

#[derive(Clone)]
pub(super) struct Entry {
    pub key: SharedString,
    pub destination: Destination,
    pub title: String,
    pub meta: String,
    pub trail: String,
    pub mark: Mark,
    pub at: u64,
    search: String,
}

impl Entry {
    pub fn new(
        key: impl Into<SharedString>,
        destination: Destination,
        title: impl Into<String>,
        mark: Mark,
    ) -> Self {
        let title = title.into();
        let search = fold_search_text(&title);
        Self {
            key: key.into(),
            destination,
            title,
            search,
            mark,
            meta: String::new(),
            trail: String::new(),
            at: 0,
        }
    }

    pub fn meta(mut self, meta: impl Into<String>) -> Self {
        self.meta = meta.into();
        self.search.push('\n');
        self.search.push_str(&fold_search_text(&self.meta));
        self
    }

    pub fn keywords(mut self, text: &str) -> Self {
        self.search.push('\n');
        self.search.push_str(&fold_search_text(text));
        self
    }

    pub fn matches(&self, query: &OutlineQuery) -> bool {
        match self.destination {
            Destination::Conversation { .. } => !query.is_empty(),
            _ => query.matches_folded(&self.search),
        }
    }
}

pub(super) struct Row<'a> {
    pub heading: Option<String>,
    pub entry: Cow<'a, Entry>,
}

pub(super) struct Results<'a> {
    pub counts: [usize; Scope::ALL.len()],
    pub rows: Vec<Row<'a>>,
}

pub(super) fn results<'a>(
    entries: impl Iterator<Item = &'a Entry>,
    query: &OutlineQuery,
    scope: Scope,
) -> Results<'a> {
    let mut by_scope: [Vec<&Entry>; Scope::ALL.len()] = std::array::from_fn(|_| Vec::new());
    let mut actions = Vec::new();
    for entry in entries.filter(|entry| entry.matches(query)) {
        if let Some(kind) = entry.destination.scope() {
            by_scope[kind as usize].push(entry);
        } else {
            actions.push(entry);
        }
    }
    for entries in &mut by_scope {
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.at));
    }
    let mut counts = std::array::from_fn(|i| by_scope[i].len());
    counts[Scope::All as usize] = counts.iter().sum::<usize>() + actions.len();
    let mut rows = Vec::new();
    if scope != Scope::All {
        let heading = if query.is_empty() {
            format!("最近的{}", scope.label())
        } else {
            format!("{} 个结果", counts[scope as usize])
        };
        let limit = if query.is_empty() { 20 } else { 50 };
        append(
            &mut rows,
            heading,
            by_scope[scope as usize].iter().copied().take(limit),
        );
    } else if query.is_empty() {
        let mut recent: Vec<_> = [Scope::Sessions, Scope::Artifacts, Scope::Routines]
            .into_iter()
            .flat_map(|kind| by_scope[kind as usize].iter().copied())
            .collect();
        recent.sort_by_key(|entry| std::cmp::Reverse(entry.at));
        append(&mut rows, "最近".into(), recent.into_iter().take(6));
        append(&mut rows, "操作".into(), actions);
    } else {
        for kind in [
            Scope::Sessions,
            Scope::Conversations,
            Scope::Artifacts,
            Scope::Routines,
            Scope::Projects,
            Scope::All,
            Scope::Settings,
        ] {
            if kind == Scope::All {
                append(&mut rows, "操作".into(), actions.iter().copied());
                continue;
            }
            let group = &by_scope[kind as usize];
            let title = if kind == Scope::Conversations {
                "在对话中"
            } else {
                kind.label()
            };
            append(&mut rows, title.into(), group.iter().copied().take(3));
            if group.len() > 3 {
                rows.push(Row {
                    heading: None,
                    entry: Cow::Owned(Entry::new(
                        SharedString::from(format!("scope-{}", kind as usize)),
                        Destination::Scope(kind),
                        format!("显示全部 {} 条", group.len()),
                        Mark::Icon("icons/hugeicons/arrow-right.svg"),
                    )),
                });
            }
        }
    }
    Results { rows, counts }
}

fn append<'a>(
    rows: &mut Vec<Row<'a>>,
    heading: String,
    entries: impl IntoIterator<Item = &'a Entry>,
) {
    let mut heading = Some(heading);
    rows.extend(entries.into_iter().map(|entry| Row {
        heading: heading.take(),
        entry: Cow::Borrowed(entry),
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn recent_and_scoped_results_limit_rows_after_sorting_and_matching() {
        let mut data: Vec<_> = (0..24)
            .map(|at| {
                let mut entry = Entry::new(
                    SharedString::from(format!("{at}")),
                    Destination::Session(Uuid::new_v4()),
                    "Résumé",
                    Mark::Harness(HarnessId::Codex),
                )
                .meta("Project");
                entry.at = at;
                entry
            })
            .collect();
        data.push(Entry::new(
            "settings",
            Destination::Action(Action::Settings),
            "打开设置",
            Mark::Icon(""),
        ));
        let recent = results(data.iter(), &OutlineQuery::default(), Scope::All);
        assert_eq!(recent.rows.len(), 7);
        assert_eq!(recent.rows[0].entry.as_ref().at, 23);
        let query = OutlineQuery::new("resume PROJECT");
        let all = results(data.iter(), &query, Scope::All);
        assert_eq!(all.counts[Scope::Sessions as usize], 24);
        assert_eq!(all.rows.len(), 4);
        assert!(matches!(
            all.rows[3].entry.as_ref().destination,
            Destination::Scope(Scope::Sessions)
        ));
        assert_eq!(results(data.iter(), &query, Scope::Sessions).rows.len(), 24);
        assert_eq!(
            results(data.iter(), &OutlineQuery::default(), Scope::Sessions)
                .rows
                .len(),
            20
        );
        assert_eq!(Scope::All.step(true), Scope::Settings);
    }
}
