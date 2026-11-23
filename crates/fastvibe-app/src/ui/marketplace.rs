use super::*;
use fastvibe_core::skills::{
    self, InstalledSkill, Inventory, PublishedSkill, SkillPublisher, SkillTarget,
};
use gpui_kit::component::FocusableExt;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Catalog,
    Installed,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Group {
    Installed,
    Publisher(SkillPublisher),
}
impl Group {
    fn title(self) -> &'static str {
        match self {
            Self::Installed => "已安装",
            Self::Publisher(p) => p.title(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Entry {
    Installed(InstalledSkill),
    Published(PublishedSkill),
}
impl Entry {
    fn name(&self) -> &str {
        match self {
            Self::Installed(s) => &s.name,
            Self::Published(s) => &s.name,
        }
    }
    fn source(&self) -> String {
        match self {
            Self::Installed(s) => s.scope.clone(),
            Self::Published(s) => s.publisher.title().into(),
        }
    }
    fn summary(&self, market: &MarketplaceState) -> String {
        match self {
            Self::Installed(s) => s.description.clone(),
            Self::Published(skill) => market
                .descriptions
                .get(&skill.web_url())
                .and_then(|d| d.as_ref().ok())
                .cloned()
                .unwrap_or_else(|| {
                    skill
                        .web_url()
                        .trim_start_matches("https://github.com/")
                        .replace("/tree/main/", "/")
                }),
        }
    }
    fn key(&self) -> String {
        match self {
            Self::Installed(s) => s.directory.display().to_string(),
            Self::Published(s) => s.web_url(),
        }
    }
}

#[derive(Default)]
pub(super) struct MarketplaceState {
    filter: Filter,
    query: Option<Entity<InputState>>,
    subscription: Option<Subscription>,
    installed: Inventory,
    local_generation: u64,
    loading_local: bool,
    catalogs: HashMap<SkillPublisher, Vec<PublishedSkill>>,
    loading_catalogs: HashSet<SkillPublisher>,
    errors: HashMap<SkillPublisher, String>,
    expanded: HashSet<Group>,
    detail: Option<Entry>,
    descriptions: HashMap<String, Result<String, String>>,
    loading_descriptions: HashSet<String>,
    installing: Option<String>,
}

impl App {
    pub(super) fn refresh_marketplace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.marketplace.query.is_none() {
            let query = cx.new(|cx| InputState::new(window, cx).placeholder("搜索技能…"));
            self.workspace.marketplace.subscription =
                Some(
                    cx.subscribe_in(&query, window, |this, _, event: &InputEvent, window, cx| {
                        if matches!(event, InputEvent::Change) {
                            this.load_visible_skill_descriptions(window, cx);
                            cx.notify();
                        }
                    }),
                );
            self.workspace.marketplace.query = Some(query);
        }
        self.load_visible_skill_descriptions(window, cx);
        self.refresh_installed_skills(window, cx);
        for publisher in SkillPublisher::ALL {
            if !self.workspace.marketplace.catalogs.contains_key(&publisher) {
                self.load_skill_catalog(publisher, window, cx);
            }
        }
    }

    fn refresh_installed_skills(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let projects = self
            .controller
            .snapshot
            .projects
            .iter()
            .filter(|p| !p.archived)
            .map(|p| (p.name.clone(), p.path.clone()))
            .collect();
        self.workspace.marketplace.local_generation += 1;
        let generation = self.workspace.marketplace.local_generation;
        self.workspace.marketplace.loading_local = true;
        let scan = cx
            .background_executor()
            .spawn(async move { skills::discover(projects) });
        cx.spawn_in(window, async move |weak, cx| {
            let result = scan.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                let state = &mut this.workspace.marketplace;
                if state.local_generation != generation {
                    return;
                }
                state.loading_local = false;
                match result {
                    Ok(inventory) => state.installed = inventory,
                    Err(e) => this.report(e, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_skill_catalog(
        &mut self,
        publisher: SkillPublisher,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .workspace
            .marketplace
            .loading_catalogs
            .insert(publisher)
        {
            return;
        }
        self.workspace.marketplace.errors.remove(&publisher);
        let fetch = cx
            .background_executor()
            .spawn(async move { publisher.catalog() });
        cx.spawn_in(window, async move |weak, cx| {
            let result = fetch.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                let market = &mut this.workspace.marketplace;
                market.loading_catalogs.remove(&publisher);
                match result {
                    Ok(skills) => {
                        market.catalogs.insert(publisher, skills);
                    }
                    Err(e) => {
                        market.errors.insert(publisher, e.to_string());
                    }
                }
                this.load_visible_skill_descriptions(window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn load_visible_skill_descriptions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != Some(WorkspacePage::Marketplace) {
            return;
        }
        let market = &mut self.workspace.marketplace;
        let capacity = 4usize.saturating_sub(market.loading_descriptions.len());
        let query = market
            .query
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        let mut visible = Vec::new();
        match &market.detail {
            Some(Entry::Published(skill)) => visible.push(skill.clone()),
            None if market.filter != Filter::Installed => {
                for publisher in SkillPublisher::ALL {
                    let limit = if market.expanded.contains(&Group::Publisher(publisher))
                        || !query.is_empty()
                    {
                        usize::MAX
                    } else {
                        6
                    };
                    visible.extend(
                        market
                            .catalogs
                            .get(&publisher)
                            .into_iter()
                            .flatten()
                            .filter(|s| {
                                query.is_empty()
                                    || s.name.to_lowercase().contains(&query)
                                    || s.publisher.title().to_lowercase().contains(&query)
                            })
                            .take(limit)
                            .cloned(),
                    );
                }
            }
            _ => {}
        }
        let pending: Vec<_> = visible
            .into_iter()
            .filter(|s| {
                let key = s.web_url();
                !market.descriptions.contains_key(&key)
                    && !market.loading_descriptions.contains(&key)
            })
            .take(capacity)
            .collect();
        for skill in pending {
            let key = skill.web_url();
            market.loading_descriptions.insert(key.clone());
            let fetch = cx
                .background_executor()
                .spawn(async move { skill.description().map_err(|error| error.to_string()) });
            cx.spawn_in(window, async move |weak, cx| {
                let result = fetch.await;
                let _ = weak.update_in(cx, |this, window, cx| {
                    let market = &mut this.workspace.marketplace;
                    market.loading_descriptions.remove(&key);
                    market.descriptions.insert(key, result);
                    this.load_visible_skill_descriptions(window, cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn open_skill(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        if let Entry::Published(skill) = &entry {
            let key = skill.web_url();
            if self
                .workspace
                .marketplace
                .descriptions
                .get(&key)
                .is_some_and(Result::is_err)
            {
                self.workspace.marketplace.descriptions.remove(&key);
            }
        }
        self.workspace.marketplace.detail = Some(entry);
        self.load_visible_skill_descriptions(window, cx);
        cx.notify();
    }

    fn import_skill(&mut self, target: SkillTarget, window: &mut Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择含有 SKILL.md 的文件夹".into()),
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = picker.await;
            let _ = weak.update_in(cx, |this, window, cx| match result {
                Ok(Ok(Some(paths))) => {
                    if let Some(source) = paths.into_iter().next() {
                        this.install_skill(
                            source.display().to_string(),
                            move || skills::install_local(&source, target),
                            window,
                            cx,
                        );
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(e)) => this.report(e, window, cx),
                Err(e) => this.report(e, window, cx),
            });
        })
        .detach();
    }

    fn install_skill(
        &mut self,
        key: String,
        operation: impl FnOnce() -> anyhow::Result<PathBuf> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.marketplace.installing.is_some() {
            return;
        }
        self.workspace.marketplace.installing = Some(key);
        let install = cx.background_executor().spawn(async move { operation() });
        cx.spawn_in(window, async move |weak, cx| {
            let result = install.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.workspace.marketplace.installing = None;
                match result {
                    Ok(path) => {
                        window.push_notification(
                            Notification::success(format!("已安装到 {}", path.display())),
                            cx,
                        );
                        this.refresh_installed_skills(window, cx);
                    }
                    Err(e) => this.report(e, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn marketplace_page(&self, width: Pixels, cx: &Context<Self>) -> Div {
        let market = &self.workspace.marketplace;
        if let Some(entry) = &market.detail {
            return self.skill_detail(entry, cx);
        }
        let query = market
            .query
            .as_ref()
            .map(|el| el.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        let mut body = div().child(workspace::subtitle(
            "浏览公开技能目录，管理本机与项目中安装的技能。",
            cx,
        ));
        let mut filters = div().flex().items_center().flex_wrap().gap_0p5();
        for (index, (filter, label)) in [
            (Filter::All, "全部"),
            (Filter::Catalog, "技能目录"),
            (Filter::Installed, "已安装"),
        ]
        .into_iter()
        .enumerate()
        {
            filters = filters.child(
                Button::new(("market-tab", index))
                    .focus_ring(false)
                    .ghost()
                    .small()
                    .label(label)
                    .when(market.filter == filter, |b| b.bg(cx.theme().sidebar_accent))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.workspace.marketplace.filter = filter;
                        this.load_visible_skill_descriptions(window, cx);
                        cx.notify();
                    })),
            );
        }
        let mut tools = div().flex().flex_wrap().gap_2().items_center();
        if let Some(input) = &market.query {
            tools = tools.child(
                div()
                    .w(px(if width < px(600.) { 160. } else { 230. }))
                    .child(
                        Input::new(input)
                            .focus_ring(false)
                            .small()
                            .prefix(app_icon("icons/hugeicons/search.svg").size(px(14.)))
                            .cleanable(true),
                    ),
            );
        }
        let weak = cx.weak_entity();
        tools = tools.child(
            Button::new("market-add")
                .focus_ring(false)
                .small()
                .label("添加")
                .icon(app_icon("icons/hugeicons/add.svg").size(crate::ui::tokens::ICON_MD))
                .disabled(market.installing.is_some())
                .dropdown_menu(move |mut menu, _, _| {
                    for target in SkillTarget::ALL {
                        let weak = weak.clone();
                        menu = menu.item(
                            PopupMenuItem::new(format!("从文件夹安装到 {}", target.title()))
                                .on_click(move |_, window, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        this.import_skill(target, window, cx)
                                    });
                                }),
                        );
                    }
                    menu
                }),
        );
        body = body.child(
            div()
                .mt(px(40.))
                .flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .justify_between()
                .child(filters)
                .child(tools),
        );
        let columns = if width <= px(760.) { 1 } else { 2 };
        let mut has_rows = false;
        for group in [
            Group::Installed,
            Group::Publisher(SkillPublisher::OpenAI),
            Group::Publisher(SkillPublisher::Anthropic),
        ] {
            if matches!(
                (market.filter, group),
                (Filter::Installed, Group::Publisher(_)) | (Filter::Catalog, Group::Installed)
            ) {
                continue;
            }
            let (entries, error, busy) = match group {
                Group::Installed => (
                    market
                        .installed
                        .skills
                        .iter()
                        .cloned()
                        .map(Entry::Installed)
                        .collect::<Vec<_>>(),
                    market.installed.errors.first(),
                    market.loading_local,
                ),
                Group::Publisher(p) => (
                    market
                        .catalogs
                        .get(&p)
                        .into_iter()
                        .flatten()
                        .cloned()
                        .map(Entry::Published)
                        .collect::<Vec<_>>(),
                    market.errors.get(&p),
                    market.loading_catalogs.contains(&p),
                ),
            };
            let mut rows: Vec<_> = entries
                .into_iter()
                .filter(|e| {
                    query.is_empty()
                        || e.name().to_lowercase().contains(&query)
                        || e.source().to_lowercase().contains(&query)
                        || e.summary(market).to_lowercase().contains(&query)
                })
                .collect();
            if rows.is_empty() && !busy && error.is_none() {
                continue;
            }
            has_rows = true;
            let expanded = market.expanded.contains(&group);
            let total = rows.len();
            if !expanded && query.is_empty() {
                rows.truncate(6);
            }
            let mut header = div().flex().items_center().justify_between().gap_2().child(
                div()
                    .text_size(px(15.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(group.title()),
            );
            header = header.child(
                Button::new(SharedString::from(format!(
                    "market-refresh-{}",
                    group.title()
                )))
                .focus_ring(false)
                .ghost()
                .xsmall()
                .disabled(busy)
                .label(if busy { "加载中…" } else { "刷新" })
                .on_click(cx.listener(move |this, _, window, cx| match group {
                    Group::Installed => this.refresh_installed_skills(window, cx),
                    Group::Publisher(p) => this.load_skill_catalog(p, window, cx),
                })),
            );
            let mut section = div().mt(px(38.)).child(header);
            if let Some(error) = error {
                section = section.child(
                    div()
                        .mt_2()
                        .text_size(px(12.))
                        .text_color(cx.theme().danger)
                        .child(error.clone()),
                );
            }
            let mut grid = div().mt(px(12.)).grid().grid_cols(columns).gap_x(px(32.));
            for entry in rows {
                let title = entry.name().to_owned();
                let desc = entry.summary(market);
                let id = SharedString::from(entry.key());
                let icon = if matches!(&entry, Entry::Installed(_)) {
                    "icons/hugeicons/folder.svg"
                } else {
                    "icons/hugeicons/layers.svg"
                };
                grid = grid.child(
                    Button::new(id)
                        .focus_ring(false)
                        .ghost()
                        .w_full()
                        .h(px(58.))
                        .px(px(8.))
                        .rounded(px(12.))
                        .accessibility_label(title.clone())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .w_full()
                                .child(
                                    div()
                                        .size(px(30.))
                                        .rounded(px(8.))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .bg(cx.theme().popover)
                                        .shadow(palette::card_shadow(cx))
                                        .child(app_icon(icon).size(crate::ui::tokens::ICON_MD)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_left()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(14.))
                                                .line_height(px(19.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(13.))
                                                .line_height(px(18.))
                                                .font_weight(FontWeight::NORMAL)
                                                .text_color(cx.theme().muted_foreground)
                                                .child(desc),
                                        ),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_skill(entry.clone(), window, cx)
                        })),
                );
            }
            section = section.child(grid);
            if total > 6 && query.is_empty() {
                section = section.child(
                    Button::new(SharedString::from(format!("market-more-{}", group.title())))
                        .focus_ring(false)
                        .ghost()
                        .small()
                        .label(if expanded {
                            "收起".to_string()
                        } else {
                            format!("显示其余 {} 项", total - 6)
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if !this.workspace.marketplace.expanded.remove(&group) {
                                this.workspace.marketplace.expanded.insert(group);
                            }
                            this.load_visible_skill_descriptions(window, cx);
                            cx.notify();
                        })),
                );
            }
            body = body.child(section);
        }
        if !has_rows {
            body = body.child(if !query.is_empty() {
                workspace::empty("没有匹配的技能", "试试其他名称或关键词。", cx)
            } else {
                workspace::empty("暂无技能", "可以从文件夹添加技能，或浏览公开技能目录。", cx)
            });
        }
        body
    }

    fn skill_detail(&self, entry: &Entry, cx: &Context<Self>) -> Div {
        let market = &self.workspace.marketplace;
        let mut detail = div().mt_3().child(
            Button::new("skill-back")
                .focus_ring(false)
                .ghost()
                .small()
                .icon(app_icon("icons/hugeicons/arrow-left.svg").size(px(14.)))
                .label("返回市场")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.marketplace.detail = None;
                    cx.notify();
                })),
        );
        let mut header = div()
            .mt_5()
            .flex()
            .gap_3()
            .items_center()
            .flex_wrap()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(20.))
                            .line_height(px(26.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(entry.name().to_owned()),
                    )
                    .child(workspace::subtle(entry.source(), cx)),
            );
        let description = match entry {
            Entry::Installed(skill) => {
                let path = skill.directory.clone().join("SKILL.md");
                let directory = skill.directory.clone();
                header = header.child(
                    Button::new("skill-show-file")
                        .focus_ring(false)
                        .small()
                        .label("显示文件")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if path.is_file() {
                                cx.reveal_path(&path);
                            } else {
                                this.report("技能文件已移动或删除", window, cx);
                                this.refresh_installed_skills(window, cx);
                            }
                        })),
                );
                detail = detail
                    .child(header)
                    .child(workspace::subtle(directory.display().to_string(), cx));
                skill.description.clone()
            }
            Entry::Published(skill) => {
                let weak = cx.weak_entity();
                let skill = skill.clone();
                let url = skill.web_url();
                let url_open = url.clone();
                let installing = market.installing.as_ref() == Some(&url);
                header = header
                    .child(
                        Button::new("skill-source")
                            .focus_ring(false)
                            .small()
                            .ghost()
                            .label("查看来源")
                            .on_click(move |_, _, cx| cx.open_url(&url_open)),
                    )
                    .child(
                        Button::new("skill-install")
                            .focus_ring(false)
                            .small()
                            .disabled(market.installing.is_some())
                            .label(if installing {
                                "安装中…"
                            } else {
                                "安装到…"
                            })
                            .dropdown_menu(move |mut menu, _, _| {
                                for target in SkillTarget::ALL {
                                    let weak = weak.clone();
                                    let skill = skill.clone();
                                    menu = menu.item(PopupMenuItem::new(target.title()).on_click(
                                        move |_, window, cx| {
                                            let skill = skill.clone();
                                            let _ = weak.update(cx, |this, cx| {
                                                this.install_skill(
                                                    skill.web_url(),
                                                    move || skill.install(target),
                                                    window,
                                                    cx,
                                                )
                                            });
                                        },
                                    ));
                                }
                                menu
                            }),
                    );
                detail = detail.child(header);
                match market.descriptions.get(&url) {
                    Some(Ok(text)) => text.clone(),
                    Some(Err(error)) => format!("读取技能说明失败 · {error}"),
                    None => "正在读取技能说明…".into(),
                }
            }
        };
        detail.child(
            div()
                .mt(px(26.))
                .flex()
                .flex_col()
                .gap_2()
                .child(workspace::section_title("说明", cx))
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(22.))
                        .child(description),
                ),
        )
    }
}
