use super::*;
use fastvibe_core::harness::model::{GitCommit, GitEvent};
use gpui_kit::component::FocusableExt;

fn row(icon: &'static str, cx: &gpui_kit::App) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .min_w_0()
        .min_h(px(24.))
        .text_size(px(13.))
        .text_color(cx.theme().muted_foreground)
        .child(app_icon(icon).size(px(14.)).flex_shrink_0())
}

fn reference(text: &str, cx: &gpui_kit::App) -> Div {
    div()
        .min_w_0()
        .truncate()
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(px(12.))
        .text_color(cx.theme().foreground)
        .child(text.to_owned())
}

pub(super) fn event(
    key: &str,
    event: &GitEvent,
    window: &mut Window,
    cx: &mut Context<App>,
) -> Div {
    match event {
        GitEvent::Branch { branch } => row("icons/hugeicons/git-branch.svg", cx)
            .child(div().flex_shrink_0().child("已切换到"))
            .child(reference(branch, cx)),
        GitEvent::Push { upstream, count } => row("icons/hugeicons/arrow-up.svg", cx)
            .child(
                div()
                    .flex_shrink_0()
                    .child(format!("已推送 {count} 个提交到")),
            )
            .child(reference(upstream, cx)),
        GitEvent::Commit { commits, more } => div()
            .min_w_0()
            .flex()
            .flex_col()
            .children(
                commits
                    .iter()
                    .map(|commit| commit_row(key, commit, window, cx)),
            )
            .when(*more != 0, |d| {
                d.child(
                    div()
                        .min_h(px(24.))
                        .pl(px(22.))
                        .text_size(px(13.))
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("另有 {more} 个提交")),
                )
            }),
        GitEvent::PullRequest { url } => row("icons/hugeicons/pull-request.svg", cx)
            .child(div().flex_shrink_0().child("已创建 Pull Request"))
            .when_some(web_url(url), |line, url| {
                let target = url.to_string();
                line.child(
                    Button::new(SharedString::from(format!("{key}-open")))
                        .focus_ring(false)
                        .ghost()
                        .compact()
                        .small()
                        .h(px(22.))
                        .min_w_0()
                        .accessibility_label(format!("打开 {target}"))
                        .child(div().truncate().child(target.clone()))
                        .on_click(move |_, window, cx| confirm_url(target.clone(), window, cx)),
                )
            }),
    }
}

fn commit_row(key: &str, commit: &GitCommit, window: &mut Window, cx: &mut Context<App>) -> Div {
    let id = format!("{key}-{}", commit.oid);
    let copied = window.use_keyed_state(SharedString::from(id.clone()), cx, |_, _| {
        Option::<std::time::Instant>::None
    });
    let done = copied
        .read(cx)
        .is_some_and(|when| when.elapsed() < Duration::from_millis(1500));
    let oid = commit.oid.clone();
    let short = oid.chars().take(7).collect::<String>();
    let label = if done { "已复制" } else { "复制提交 ID" };
    row("icons/hugeicons/git-commit.svg", cx).child(
        div()
            .flex()
            .items_center()
            .min_w_0()
            .gap(px(4.))
            .child(div().flex_shrink_0().child("已提交"))
            .child(
                Button::new(SharedString::from(format!("{id}-copy")))
                    .focus_ring(false)
                    .ghost()
                    .small()
                    .compact()
                    .h(px(22.))
                    .px(px(2.))
                    .flex_shrink_0()
                    .tooltip(label)
                    .accessibility_label(label)
                    .child(
                        reference(&short, cx)
                            .when(done, |text| text.text_color(cx.theme().success)),
                    )
                    .on_click(cx.listener(move |_, _, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(oid.clone()));
                        copied.update(cx, |stamp, _| *stamp = Some(std::time::Instant::now()));
                        cx.notify();
                        cx.spawn_in(window, async |app, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(1500))
                                .await;
                            let _ = app.update(cx, |_, cx| cx.notify());
                        })
                        .detach();
                    })),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(cx.theme().foreground)
                    .child(commit.subject.clone()),
            ),
    )
}

fn confirm_url(url: String, window: &mut Window, cx: &mut gpui_kit::App) {
    window.open_dialog(cx, move |dialog, _, _| {
        let target = url.clone();
        dialog
            .title("打开链接？")
            .width(px(420.))
            .child(
                div()
                    .min_w_0()
                    .text_size(px(12.))
                    .child(gpui_kit::base::SelectableText::new(
                        "git-link-address",
                        url.clone(),
                    )),
            )
            .footer(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        Button::new("cancel-git-link")
                            .focus_ring(false)
                            .label("取消")
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("open-git-link")
                            .focus_ring(false)
                            .primary()
                            .label("在浏览器中打开")
                            .on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                cx.open_url(&target);
                            }),
                    ),
            )
    });
}
