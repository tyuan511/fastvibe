use super::*;
use gpui_kit::component::FocusableExt;

impl App {
    pub(super) fn proposed_plan(
        &self,
        key: &str,
        source: ProposalSource,
        view: &ViewState,
        live: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.expanded_details.contains(key);
        let toggle_key = key.to_owned();
        let action = if open { "收起计划" } else { "查看计划" };
        let muted = cx.theme().muted_foreground;
        let mut card = div()
            .min_w_0()
            .rounded(px(10.))
            .border(px(0.5))
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .child(
                div()
                    .min_h(px(44.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .pt(px(10.))
                    .pl(px(16.))
                    .pr(px(10.))
                    .child(
                        app_icon("icons/hugeicons/file-edit.svg")
                            .size(px(16.))
                            .text_color(muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child("计划"),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{key}-toggle")))
                            .focus_ring(false)
                            .ghost()
                            .xsmall()
                            .compact()
                            .h(tokens::CONTROL_SM)
                            .pl(px(10.))
                            .pr(px(8.))
                            .rounded(tokens::RADIUS_MD)
                            .accessibility_label(action)
                            .child(
                                tokens::button_row(tokens::TEXT_CAPTION, px(4.))
                                    .child(action)
                                    .child(
                                        app_icon(if open {
                                            "icons/hugeicons/arrow-up.svg"
                                        } else {
                                            "icons/hugeicons/arrow-down.svg"
                                        })
                                        .size(tokens::ICON_SM),
                                    ),
                            )
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if !app.expanded_details.insert(toggle_key.clone()) {
                                    app.expanded_details.remove(&toggle_key);
                                }
                                app.scroller.update(cx, |s, cx| s.remeasure(cx));
                                cx.notify();
                            })),
                    ),
            );
        if open {
            card = card.child(
                div()
                    .pt(px(8.))
                    .px(px(12.))
                    .pb(px(12.))
                    .child(self.plan_body(
                        key,
                        source.body(view).into_owned().into(),
                        live,
                        false,
                        window,
                        cx,
                    )),
            );
        } else {
            card = card.pb(px(10.));
        }
        card
    }

    pub(in crate::ui) fn plan_body(
        &self,
        key: &str,
        markdown: SharedString,
        live: bool,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let document = self.message_markdown(
            format!("{key}-body").into(),
            &markdown,
            live,
            Prose::Document(self.controller.text_size()),
            cx,
        );
        let body = if preview {
            self.detail_preview(
                &format!("{key}-plan-preview"),
                clamp::PreviewKind::Plan,
                document,
                cx,
            )
            .into_any_element()
        } else {
            document.into_any_element()
        };
        div().relative().min_w_0().pr(px(28.)).child(body).child(
            div()
                .absolute()
                .top(px(-4.))
                .right(px(-6.))
                .child(markdown::copy_action(
                    key,
                    "复制计划",
                    markdown,
                    28.,
                    window,
                    cx,
                )),
        )
    }
}
