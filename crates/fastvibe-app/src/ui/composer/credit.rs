use super::*;
use fastvibe_app::presentation::ending::credit_retry;
use fastvibe_core::repository::RunView;
use gpui_kit::component::FocusableExt;

impl App {
    pub(super) fn credit_run(&self) -> Option<&RunView> {
        credit_retry(self.controller.active()?, self.controller.view.as_ref()?)
    }

    pub(in crate::ui) fn credit_model_name(&self, run: &RunView) -> Option<String> {
        let id = [
            Some(run.requested_model.as_str()),
            run.view.model.as_deref(),
        ]
        .into_iter()
        .flatten()
        .find(|id| !matches!(*id, "" | "default" | "<synthetic>"))?;
        let catalogs = self.controller.catalogs();
        let name = catalogs
            .get(&run.harness)
            .and_then(|ms| ms.iter().find(|m| m.id == id))
            .map(|m| m.label.as_str())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(id);
        Some(name.rsplit('/').next().unwrap_or(name).to_owned())
    }

    pub(super) fn credit_strip(
        &self,
        run: &RunView,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = run.run_id;
        let session = self.controller.snapshot.active_session;
        let name = self.credit_model_name(run);
        let can_switch = self
            .controller
            .registry
            .get(run.harness)
            .is_some_and(|h| h.capabilities().model_selection);
        let label = format!(
            "{}的服务商余额已用完。{}",
            name.as_deref().unwrap_or("当前模型"),
            if can_switch {
                "充值或换一个模型后继续。"
            } else {
                "充值后继续。"
            }
        );
        let theme = cx.theme();
        div()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(10.))
            .gap_y(px(6.))
            .mt(px(-4.))
            .mx(px(-6.))
            .mb(px(10.))
            .pl(px(12.))
            .pr(px(8.))
            .py(px(8.))
            .rounded(px(10.))
            .border(px(0.5))
            .border_color(theme.border)
            .bg(theme.secondary)
            .text_size(crate::ui::tokens::TEXT_CAPTION)
            .line_height(px(18.))
            .child(
                app_icon("icons/hugeicons/wallet.svg")
                    .size(px(16.))
                    .text_color(theme.warning)
                    .flex_shrink_0(),
            )
            .child(div().min_w_0().flex_1().flex_basis(px(192.)).child(label))
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_shrink_0()
                    .child(
                        Button::new("credit-retry")
                            .focus_ring(false)
                            .xsmall()
                            .px(px(8.))
                            .child(app_icon("icons/hugeicons/refresh.svg").size(px(12.)))
                            .label("重试")
                            .accessibility_label("重新发送余额不足的这轮消息")
                            .on_click(cx.listener(move |app, _, w, cx| {
                                if app.credit_run().is_some_and(|r| r.run_id == id) {
                                    app.retry_failed_turn(id, w, cx);
                                }
                            })),
                    )
                    .when(can_switch, |buttons| {
                        buttons.child(
                            Button::new("credit-switch-model")
                                .focus_ring(false)
                                .xsmall()
                                .px(px(8.))
                                .label("切换模型")
                                .on_click(cx.listener(move |app, _, w, cx| {
                                    if app.controller.snapshot.active_session == session
                                        && app.credit_run().is_some_and(|r| r.run_id == id)
                                    {
                                        app.open_models(false, w, cx);
                                    }
                                })),
                        )
                    }),
            )
    }
}
