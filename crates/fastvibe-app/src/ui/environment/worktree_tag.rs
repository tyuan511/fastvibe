//! The managed worktree's name and location in the chat and the sidebar.
use super::*;
use fastvibe_core::Session;

#[derive(Clone)]
pub(in crate::ui) struct Label {
    branch: String,
    path: PathBuf,
}

impl App {
    pub(in crate::ui) fn worktree_label(
        &self,
        session: &Session,
        cx: &Context<Self>,
    ) -> Option<Label> {
        let recorded = session.checkout.as_ref();
        let live = std::iter::once(self)
            .chain(self.panes.peers().map(|pane| pane.read(cx)))
            .filter(|pane| pane.working_directory() == Some(session.working_directory.as_path()))
            .filter_map(App::current_worktree)
            .find(|tree| tree.linked && recorded.is_none_or(|checkout| checkout.path == tree.root));
        if let Some(tree) = live {
            return Some(Label {
                branch: tree.head.clone(),
                path: tree.root.clone(),
            });
        }
        let checkout = recorded?;
        Some(Label {
            branch: checkout.branch.clone(),
            path: checkout.path.clone(),
        })
    }

    pub(in crate::ui) fn missing_checkout_line(&self, cx: &Context<Self>) -> Option<Div> {
        if self.active_checkout_availability() != Some(Availability::Missing) {
            return None;
        }
        let session = self.controller.active()?;
        let checkout = session.checkout.as_ref()?;
        if session.archived {
            return None;
        }
        let preparing = self.controller.preparing_checkout(session.id);
        Some(
            div()
                .min_h(px(28.))
                .min_w_0()
                .px(px(12.))
                .py(px(4.))
                .flex()
                .items_start()
                .gap(px(8.))
                .text_size(px(12.))
                .text_color(cx.theme().muted_foreground)
                .child(if preparing {
                    Spinner::new().with_size(px(14.)).into_any_element()
                } else {
                    app_icon("icons/hugeicons/information-circle.svg")
                        .size(px(14.))
                        .text_color(cx.theme().info)
                        .into_any_element()
                })
                .child(div().min_w_0().child(if preparing {
                    format!("正在从 {} 恢复工作树…", checkout.branch)
                } else {
                    format!(
                        "工作树目录已不存在。下次发送消息时会从 {} 恢复工作树。",
                        checkout.branch
                    )
                })),
        )
    }

    pub(in crate::ui) fn gone_checkout_bar(&self, cx: &Context<Self>) -> Option<Div> {
        if self.active_checkout_availability() != Some(Availability::BranchGone)
            || self.controller.active()?.archived
        {
            return None;
        }
        Some(
            div()
                .min_h(px(36.))
                .min_w_0()
                .px(px(12.))
                .py(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(10.))
                .bg(cx.theme().secondary)
                .text_size(px(13.))
                .text_color(cx.theme().muted_foreground)
                .child(icon())
                .child(div().min_w_0().child("此会话的工作树目录和分支已不存在。")),
        )
    }
}

fn icon() -> Icon {
    app_icon("icons/hugeicons/git-fork.svg")
        .size(crate::ui::tokens::ICON_SM)
        .flex_shrink_0()
}

impl Label {
    pub(in crate::ui) fn title(&self) -> String {
        format!("工作树 {}", self.branch)
    }

    pub(in crate::ui) fn hint(&self, cx: &gpui_kit::App) -> Div {
        div()
            .max_w(px(340.))
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_size(px(12.))
            .child(div().whitespace_normal().child(self.title()))
            .child(
                div()
                    .min_w_0()
                    .whitespace_normal()
                    .text_size(px(11.))
                    .font_family(cx.theme().mono_font_family.clone())
                    .opacity(0.8)
                    .child(self.path.display().to_string()),
            )
    }

    pub(in crate::ui) fn header(self, cx: &gpui_kit::App) -> Stateful<Div> {
        let branch = self.branch.clone();
        div()
            .id("header-worktree")
            .role(accesskit::Role::Image)
            .aria_label(self.title())
            .flex()
            .flex_none()
            .min_w_0()
            .h(px(24.))
            .px(px(8.))
            .gap(px(6.))
            .items_center()
            .rounded(crate::ui::tokens::RADIUS_MD)
            .bg(cx.theme().secondary)
            .text_color(cx.theme().muted_foreground)
            .hover(|style| {
                style
                    .bg(cx.theme().accent)
                    .text_color(cx.theme().foreground)
            })
            .child(icon())
            .child(
                div()
                    .max_w(px(160.))
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(cx.theme().foreground)
                    .child(branch),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .tooltip(move |window, cx| {
                let label = self.clone();
                Tooltip::element(move |_, cx| label.hint(cx)).build(window, cx)
            })
    }

    pub(in crate::ui) fn sidebar_mark(&self, cx: &gpui_kit::App) -> Stateful<Div> {
        div()
            .id("sidebar-worktree-mark")
            .role(accesskit::Role::Image)
            .aria_label(self.title())
            .flex()
            .flex_none()
            .h(px(20.))
            .px(px(3.))
            .items_center()
            .text_color(cx.theme().muted_foreground)
            .child(icon())
    }
}
