//! Rows in the branch popover share pointer and keyboard focus. Commit files keep
//! their parent identity even when several commits contain the same path.
use super::*;
use gpui_kit::component::FocusableExt;
use gpui_kit::component::hover_card::HoverCard;
use std::cell::Cell;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Target {
    Action(&'static str),
    Change(PathBuf),
    Commit(String),
    File(String, PathBuf),
    Check(u64, usize),
}

struct Row {
    target: Target,
    focus: FocusHandle,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Row {
    fn focus(&self, scroll: &ScrollHandle, w: &mut Window, cx: &mut gpui_kit::App) {
        self.focus.focus(w, cx);
        if let Some(bounds) = self.bounds.get() {
            let view = scroll.bounds();
            let delta = if bounds.top() < view.top() {
                view.top() - bounds.top()
            } else {
                (view.bottom() - bounds.bottom()).min(px(0.))
            };
            if delta != px(0.) {
                scroll.set_offset(scroll.offset() + point(px(0.), delta));
            }
        }
    }
}

pub(super) struct StatusRows<'a> {
    window: &'a mut Window,
    rows: Vec<Row>,
}

impl<'a> StatusRows<'a> {
    pub fn new(window: &'a mut Window) -> Self {
        Self {
            window,
            rows: vec![],
        }
    }

    pub fn button(
        &mut self,
        target: Target,
        button: Button,
        enabled: bool,
        cx: &mut Context<BranchPanel>,
    ) -> Div {
        if !enabled {
            return div().child(button.disabled(true));
        }
        let focus = self
            .window
            .use_keyed_state(
                SharedString::from(format!("branch-status-focus-{target:?}")),
                cx,
                |_, cx| cx.focus_handle(),
            )
            .read(cx)
            .clone();
        let bounds = Rc::new(Cell::new(None));
        self.rows.push(Row {
            target,
            focus: focus.clone(),
            bounds: bounds.clone(),
        });
        div()
            .min_w_0()
            .on_children_prepainted(move |items, _, _| bounds.set(items.first().copied()))
            .child(
                button
                    .track_focus(&focus)
                    .when(focus.is_focused(self.window), |b| b.bg(cx.theme().accent)),
            )
            .on_mouse_move(move |_, w, cx| {
                if !focus.is_focused(w) {
                    focus.focus(w, cx);
                }
            })
    }

    pub fn finish(
        self,
        content: Div,
        panel: &BranchPanel,
        initial: bool,
        branch: String,
        cx: &mut Context<BranchPanel>,
    ) -> Div {
        if initial {
            let first = self
                .rows
                .first()
                .filter(|_| self.window.last_input_was_keyboard());
            let focus = first
                .map(|r| &r.focus)
                .unwrap_or(&panel.status_focus)
                .clone();
            self.window.defer(cx, move |w, cx| focus.focus(w, cx));
        }
        let scroll = panel.status_scroll.clone();
        content
            .track_focus(&panel.status_focus)
            .capture_key_down(cx.listener(move |panel, event: &KeyDownEvent, w, cx| {
                let key = &event.keystroke;
                let at = self.rows.iter().position(|r| r.focus.is_focused(w));
                let target = at.map(|i| &self.rows[i].target);
                let mods = key.modifiers;
                if (key.key == "f10" && mods.shift
                    || matches!(key.key.as_str(), "menu" | "contextmenu"))
                    && !mods.control
                    && !mods.alt
                    && !mods.platform
                {
                    let Some(row) = at.map(|i| &self.rows[i]) else {
                        return;
                    };
                    let (Target::Commit(id), Some(bounds)) = (&row.target, row.bounds.get()) else {
                        return;
                    };
                    panel.open_commit_menu(
                        id,
                        bounds.bottom_left() + point(px(32.), px(0.)),
                        &row.focus,
                        w,
                        cx,
                    );
                } else if key.key == "c"
                    && !mods.shift
                    && !mods.alt
                    && (if cfg!(target_os = "macos") {
                        mods.platform && !mods.control
                    } else {
                        mods.control && !mods.platform
                    })
                {
                    let selected = gpui_kit::base::TextSelection::selected_text(w, cx);
                    if !selected.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(selected));
                    } else if let Some(Target::Commit(id)) = target {
                        panel.copy_commit(id, cx);
                    } else {
                        cx.write_to_clipboard(ClipboardItem::new_string(branch.clone()));
                    }
                } else if mods.modified() {
                    return;
                } else if let Some(next) = move_row(&key.key, at, self.rows.len()) {
                    self.rows[next].focus(&scroll, w, cx);
                } else {
                    match (key.key.as_str(), target) {
                        ("right", Some(Target::Commit(id))) if !panel.expanded.contains(id) => {
                            panel.toggle_commit(id, cx)
                        }
                        ("left", Some(Target::Commit(id))) if panel.expanded.contains(id) => {
                            panel.toggle_commit(id, cx)
                        }
                        ("left", Some(Target::File(id, _))) => {
                            if let Some(parent) = self
                                .rows
                                .iter()
                                .find(|r| matches!(&r.target,Target::Commit(oid) if oid==id))
                            {
                                parent.focus(&scroll, w, cx);
                            }
                        }
                        _ => return,
                    }
                }
                w.prevent_default();
                cx.stop_propagation();
            }))
    }
}

fn move_row(key: &str, at: Option<usize>, len: usize) -> Option<usize> {
    let end = len.checked_sub(1)?;
    Some(match key {
        "down" => at.map_or(0, |n| n.saturating_add(1).min(end)),
        "up" => at.map_or(end, |n| n.saturating_sub(1)),
        "home" => 0,
        "end" => end,
        _ => return None,
    })
}

pub(super) fn counts((add, del): (u64, u64), cx: &gpui_kit::App) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .gap(px(4.))
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(px(11.))
        .child(
            div()
                .text_color(cx.theme().success)
                .child(format!("+{add}")),
        )
        .child(div().text_color(cx.theme().danger).child(format!("−{del}")))
}

pub(super) fn file_button(
    id: SharedString,
    path: &Path,
    previous: Option<&Path>,
    status: char,
    nested: bool,
    stats: Option<(u64, u64)>,
    cx: &gpui_kit::App,
) -> Button {
    let (letter, color) = match status {
        '?' | 'A' => ('A', cx.theme().success),
        'U' | '!' => ('!', cx.theme().danger),
        'D' => ('D', cx.theme().danger),
        other => (other, cx.theme().warning),
    };
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned();
    let folder = path.parent().unwrap_or(Path::new("")).display().to_string();
    let title = previous.map_or_else(
        || path.display().to_string(),
        |old| format!("{} → {}", old.display(), path.display()),
    );
    super::panel::row(id)
        .h(px(28.))
        .gap(px(9.))
        .when(nested, |b| b.pl(px(22.)))
        .accessibility_label(format!("打开文件差异 · {title}"))
        .tooltip(title)
        .child(
            div()
                .size(px(16.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .bg(color.opacity(0.12))
                .child(letter.to_string()),
        )
        .child(div().min_w_0().truncate().text_size(px(13.)).child(name))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.))
                .text_color(cx.theme().muted_foreground)
                .child(folder),
        )
        .when_some(stats, |b, s| b.child(counts(s, cx)))
}

fn commit_card(
    id: &str,
    title: &str,
    date: &str,
    details: Option<&Result<sync::CommitDetails, String>>,
    owner: WeakEntity<BranchPanel>,
    cx: &gpui_kit::App,
) -> Div {
    use gpui_kit::base::SelectableText;
    let muted = cx.theme().muted_foreground;
    let info = details.and_then(|r| r.as_ref().ok());
    let error = details.and_then(|r| r.as_ref().err());
    let author = info.map_or_else(|| date.to_owned(), |d| format!("{} · {date}", d.author));
    let sha = id.to_owned();
    let mut card = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(5.))
        .text_size(px(12.))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(SelectableText::new("commit-subject", title.to_owned())),
        );
    if let Some(description) = info.map(|d| &d.description).filter(|s| !s.is_empty()) {
        card = card.child(
            div()
                .id("commit-body-scroll")
                .max_h(px(160.))
                .overflow_y_scroll()
                .child(SelectableText::new("commit-body", description.clone())),
        );
    } else if details.is_none() {
        card = card.child(div().text_color(muted).child("正在读取提交…"));
    }
    card.child(
        div()
            .text_color(muted)
            .child(SelectableText::new("commit-author", author)),
    )
    .child(div().mt(px(5.)).h(px(1.)).bg(cx.theme().border))
    .child(
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_color(muted)
            .when_some(info, |r, d| {
                let totals = d
                    .files
                    .iter()
                    .filter_map(|f| f.line_counts)
                    .fold((0, 0), |(a, r), (x, y)| (a + x, r + y));
                r.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(format!("{} 个文件", d.files.len())),
                )
                .child(counts(totals, cx))
            })
            .when_some(error, |r, e| {
                r.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().danger)
                        .child(e.lines().next().unwrap_or(e).to_owned()),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(11.))
                    .child(SelectableText::new("commit-short-id", id[..7].to_owned())),
            )
            .child(
                Button::new("copy-commit-id")
                    .focus_ring(false)
                    .ghost()
                    .compact()
                    .size(px(22.))
                    .p_0()
                    .accessibility_label("复制完整提交 SHA")
                    .tooltip("复制完整提交 SHA")
                    .child(app_icon("icons/hugeicons/copy.svg").size(crate::ui::tokens::ICON_SM))
                    .on_click(move |_, _, cx| {
                        let _ = owner.update(cx, |p, cx| p.copy_commit(&sha, cx));
                    }),
            ),
    )
}

impl BranchPanel {
    fn commit_actions(
        &self,
        commit: &sync::Commit,
        owner: WeakEntity<Self>,
    ) -> impl Fn(PopupMenu) -> PopupMenu + use<> {
        let oid = commit.oid.clone();
        let subject = commit.subject.clone();
        let link = self.data().filter(|_| commit.pushed).and_then(|s| {
            s.github_repository
                .as_ref()
                .map(|repo| format!("{repo}/commit/{oid}"))
        });
        move |menu| {
            let sha_owner = owner.clone();
            let sha = oid.clone();
            let message_owner = owner.clone();
            let id = oid.clone();
            let subject = subject.clone();
            menu.item(
                PopupMenuItem::new("复制提交 SHA")
                    .icon(app_icon("icons/hugeicons/copy.svg"))
                    .on_click(move |_, _, cx| {
                        let _ = sha_owner.update(cx, |p, cx| p.copy_commit(&sha, cx));
                    }),
            )
            .item(
                PopupMenuItem::new("复制提交信息")
                    .icon(app_icon("icons/hugeicons/copy.svg"))
                    .on_click(move |_, _, cx| {
                        let _ = message_owner.update(cx, |p, cx| p.copy_message(&id, &subject, cx));
                    }),
            )
            .when_some(link.clone(), |menu, url| {
                menu.separator().item(
                    PopupMenuItem::new("在 GitHub 查看提交")
                        .icon(app_icon("icons/hugeicons/link-square.svg"))
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            })
        }
    }

    fn open_commit_menu(
        &mut self,
        oid: &str,
        at: Point<Pixels>,
        focus: &FocusHandle,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(status) = self.data() else { return };
        let Some(commit) = status.commits.iter().find(|c| c.oid == oid) else {
            return;
        };
        let actions = self.commit_actions(commit, cx.weak_entity());
        let menu = PopupMenu::build(w, cx, |menu, _, _| {
            actions(menu.action_context(focus.clone()))
        });
        cx.subscribe(&menu, |panel, closed, _: &DismissEvent, cx| {
            if panel
                .commit_menu
                .as_ref()
                .is_some_and(|(_, menu)| *menu == closed)
            {
                panel.commit_menu = None;
                cx.notify();
            }
        })
        .detach();
        menu.focus_handle(cx).focus(w, cx);
        self.commit_menu = Some((at, menu));
        cx.notify();
    }

    fn commit_hover(&mut self, oid: &str, open: bool, cx: &mut Context<Self>) {
        if open {
            self.hover_cooldown = None;
            self.warm_commit = Some(oid.to_owned());
            self.load_commit(oid, cx);
            cx.notify();
        } else if self.warm_commit.as_deref() == Some(oid) {
            self.hover_cooldown = Some(cx.spawn(async |panel, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let _ = panel.update(cx, |p, cx| {
                    p.warm_commit = None;
                    cx.notify();
                });
            }));
        }
    }

    pub(super) fn commit_row(
        &self,
        commit: &sync::Commit,
        nav: &mut StatusRows<'_>,
        cx: &mut Context<Self>,
    ) -> Div {
        let oid = &commit.oid;
        let click_id = oid.clone();
        let copied = self.copied.as_ref().is_some_and(|(id, _)| id == oid);
        let row = super::panel::row(SharedString::from(format!("commit-{oid}")))
            .h(px(26.))
            .gap(px(10.))
            .accessibility_label(format!(
                "{}提交文件 · {}",
                if self.expanded.contains(oid) {
                    "收起"
                } else {
                    "展开"
                },
                commit.subject
            ))
            .child(
                div()
                    .flex_shrink_0()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_color(cx.theme().muted_foreground)
                    .text_size(px(11.))
                    .child(oid[..7].to_owned()),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(px(12.))
                    .child(commit.subject.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .text_color(cx.theme().muted_foreground)
                    .child(if copied {
                        "已复制".into()
                    } else {
                        relative_time(commit.authored_ms)
                    }),
            )
            .on_click(cx.listener(move |p, _, _, cx| p.toggle_commit(&click_id, cx)));
        let row = nav.button(Target::Commit(oid.clone()), row, true, cx);
        let actions = self.commit_actions(commit, cx.weak_entity());
        let row = row
            .id(SharedString::from(format!("commit-menu-{oid}")))
            .context_menu(move |menu, _, _| actions(menu));
        let load = oid.clone();
        let card_id = oid.clone();
        let title = commit.subject.clone();
        let date = chrono::DateTime::from_timestamp_millis(commit.authored_ms as i64)
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        let owner = cx.weak_entity();
        let tip = HoverCard::new(SharedString::from(format!("commit-card-{oid}")))
            .anchor(Anchor::RightCenter)
            .trigger_style(StyleRefinement::default().w_full())
            .open_delay(if self.warm_commit.is_some() {
                Duration::ZERO
            } else {
                Duration::from_millis(500)
            })
            .close_delay(Duration::from_millis(150))
            .trigger(row)
            .on_open_change(cx.listener(move |p, open, _, cx| {
                p.commit_hover(&load, *open, cx);
            }))
            .w(px(300.).min(nav.window.viewport_size().width - px(16.)))
            .pt(px(12.))
            .pr(px(12.))
            .pb(px(8.))
            .pl(px(14.))
            .content(move |_, _, cx| {
                let panel = owner.upgrade();
                let state = panel.as_ref().map(|p| p.read(cx));
                let details = state.and_then(|p| p.details.get(&card_id)?.as_ref());
                commit_card(&card_id, &title, &date, details, owner.clone(), cx)
            });
        let mut group = div().w_full().min_w_0().child(tip);
        if self.expanded.contains(oid) {
            match self.details.get(oid).and_then(Option::as_ref) {
                Some(Ok(details)) => {
                    for (i, file) in details.files.iter().enumerate() {
                        let open_id = oid.clone();
                        let file_copy = file.clone();
                        let button = file_button(
                            format!("commit-file-{oid}-{i}").into(),
                            &file.path,
                            file.previous.as_deref(),
                            file.status,
                            true,
                            file.line_counts,
                            cx,
                        )
                        .on_click(cx.listener(move |p, _, w, cx| {
                            p.open_patch(open_id.clone(), file_copy.clone(), w, cx)
                        }));
                        group = group.child(nav.button(
                            Target::File(oid.clone(), file.path.clone()),
                            button,
                            true,
                            cx,
                        ));
                    }
                }
                Some(Err(error)) => {
                    group = group.child(
                        div()
                            .pl(px(22.))
                            .text_size(px(12.))
                            .text_color(cx.theme().danger)
                            .child(error.clone()),
                    )
                }
                None => {
                    group = group.child(
                        div()
                            .pl(px(22.))
                            .text_size(px(12.))
                            .text_color(cx.theme().muted_foreground)
                            .child("正在读取文件…"),
                    )
                }
            }
        }
        group
    }
}

#[cfg(test)]
mod tests {
    use super::move_row;

    #[test]
    fn arrows_enter_from_either_end_and_stop_at_the_visible_bounds() {
        for (key, at, expected) in [
            ("up", None, 3),
            ("down", None, 0),
            ("up", Some(0), 0),
            ("down", Some(3), 3),
            ("down", Some(1), 2),
            ("up", Some(1), 0),
            ("home", Some(2), 0),
            ("end", Some(1), 3),
        ] {
            assert_eq!(move_row(key, at, 4), Some(expected));
        }
        assert_eq!(move_row("down", None, 0), None);
        assert_eq!(move_row("left", Some(1), 4), None);
    }
}
