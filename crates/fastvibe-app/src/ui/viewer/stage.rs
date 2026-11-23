use super::bar::control;
use super::*;
use gpui_kit::component::FocusableExt;

impl PictureViewer {
    pub(super) fn stage_element(
        &self,
        w: &Window,
        cx: &Context<Self>,
        layers: transition::Layers,
        chrome: f32,
    ) -> impl IntoElement + use<> {
        let mut stage_el = div()
            .id("picture-stage")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .group("picture-stage")
            .on_mouse_move(
                cx.listener(|s, e: &MouseMoveEvent, _, _| s.scrim_press.moved(e.position)),
            )
            .child(
                div()
                    .id("picture-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, e: &MouseDownEvent, _, _| s.scrim_press.start(e.position)),
                    )
                    .on_click(cx.listener(|s, e: &ClickEvent, _, cx| {
                        if s.scrim_press.click(e.position()) {
                            s.close(cx);
                        }
                    })),
            );
        stage_el = stage_el.children(layers.previous);
        match (&self.loaded, self.stage(w), layers.current) {
            (_, _, Some(moving)) => {
                stage_el = stage_el.child(moving);
            }
            (Some(Ok(loaded)), Some(stage), _) => {
                let scale = self.camera.scale(stage);
                let pan = self.camera.offset(stage);
                let width = stage.image.width * scale;
                let height = stage.image.height * scale;
                stage_el = stage_el
                    .child(
                        div()
                            .id("viewer-picture")
                            .occlude()
                            .absolute()
                            .w(px(width))
                            .h(px(height))
                            .left(px((stage.room.width - width) / 2. + pan.x))
                            .top(px((stage.room.height - height) / 2. + pan.y))
                            .child(
                                img(loaded.image.clone())
                                    .size_full()
                                    .object_fit(ObjectFit::Contain),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                                    if e.click_count == 2 {
                                        s.camera.toggle(Self::anchor(e.position, stage, w), stage);
                                        cx.notify();
                                    }
                                    s.dragging = Some(e.position);
                                }),
                            ),
                    )
                    .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                        if e.pressed_button != Some(MouseButton::Left) {
                            s.dragging = None;
                            return;
                        }
                        if let Some(old) = s.dragging.as_mut() {
                            let delta = e.position - *old;
                            *old = e.position;
                            s.camera.shift(
                                point(logical_width(delta.x), logical_width(delta.y)),
                                stage,
                            );
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|s, _, _, _| s.dragging = None),
                    )
                    .on_pinch(cx.listener(move |s, e: &PinchEvent, w, cx| {
                        s.camera.zoom_to(
                            s.camera.scale(stage) * (1. + e.delta),
                            Self::anchor(e.position, stage, w),
                            stage,
                        );
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .on_scroll(cx.listener(move |s, e: &ScrollEvent, w, cx| {
                        let delta = e.delta.pixel_delta(px(16.));
                        if e.modifiers.platform || e.modifiers.control {
                            let scale = s.camera.scale(stage)
                                * (logical_width(delta.y).clamp(-50., 50.) * 0.01).exp();
                            s.camera
                                .zoom_to(scale, Self::anchor(e.position, stage, w), stage);
                        } else {
                            s.camera.shift(
                                point(logical_width(delta.x), logical_width(delta.y)),
                                stage,
                            );
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }));
            }
            _ if self.player.is_some() => {
                stage_el = stage_el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(self.player.as_ref().unwrap().clone()),
                );
            }
            _ => {
                let body = if let Some(Err(e)) = &self.loaded {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(e.clone())
                        .child(
                            control("viewer-retry", "重试", "icons/hugeicons/refresh.svg", cx)
                                .on_click(cx.listener(|s, _, _, cx| s.load(cx))),
                        )
                        .into_any_element()
                } else {
                    Spinner::new().into_any_element()
                };
                stage_el = stage_el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(body),
                );
            }
        }
        for (next, visible, id, label, icon) in [
            (
                false,
                self.index > 0,
                "viewer-previous",
                "上一个",
                "icons/hugeicons/arrow-left.svg",
            ),
            (
                true,
                self.index + 1 < self.items.len(),
                "viewer-next",
                "下一个",
                "icons/hugeicons/arrow-right.svg",
            ),
        ] {
            if visible {
                stage_el = stage_el.child(
                    div()
                        .absolute()
                        .opacity(chrome)
                        .top(relative(0.5))
                        .mt(px(-16.))
                        .when(next, |d| d.right(px(12.)))
                        .when(!next, |d| d.left(px(12.)))
                        .child(
                            Button::new(id)
                                .focus_ring(false)
                                .ghost()
                                .compact()
                                .size(px(32.))
                                .p_0()
                                .rounded_full()
                                .bg(cx.theme().popover)
                                .shadow_md()
                                .opacity(0.)
                                .group_hover("picture-stage", |s| s.opacity(1.))
                                .focus_visible(|s| s.opacity(1.))
                                .accessibility_label(label)
                                .tooltip(label)
                                .child(
                                    app_icon(icon)
                                        .size(px(16.))
                                        .text_color(cx.theme().popover_foreground),
                                )
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.select(
                                        if next {
                                            s.index + 1
                                        } else {
                                            s.index.saturating_sub(1)
                                        },
                                        w,
                                        cx,
                                    )
                                })),
                        ),
                );
            }
        }
        stage_el
    }
}
