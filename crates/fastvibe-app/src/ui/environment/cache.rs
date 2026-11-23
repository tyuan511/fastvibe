//! A cache belongs to the current native session. Only this meter and its
//! open popover tick; the composer is notified once when the cache expires.
use super::{context::number, *};
use fastvibe_core::harness::cache::{CacheExpiry, CachePhase, MINUTE};
use gpui_kit::component::FocusableExt;
use gpui_kit::component::popover::Popover;

const TIMER: &str = "icons/hugeicons/timer-02.svg";

impl App {
    fn cache_expiry(&self) -> Option<CacheExpiry> {
        self.controller.active()?.prompt_cache()?.expiry()
    }

    pub(super) fn cache_button(
        &self,
        compact: bool,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement> {
        let session = self.controller.active()?;
        Some(CacheControl {
            session: session.id,
            owner: cx.weak_entity(),
            props: MeterProps {
                expiry: self.cache_expiry()?,
                used: self.controller.tray_context().usage.used,
                running: session.state.is_active(),
                compact,
            },
        })
    }

    pub(in crate::ui) fn cache_model_note(&self) -> Option<String> {
        let session = self.controller.active()?;
        if session.harness != HarnessId::ClaudeCode
            || session.state.is_active()
            || self.cache_expiry()?.phase(now_ms()) == CachePhase::Expired
        {
            return None;
        }
        Some(match self.controller.tray_context().usage.used {
            Some(n) => format!("修改设置会重写约 {} token 的提示缓存", number(n)),
            None => "修改设置会重写当前提示缓存".into(),
        })
    }

    pub(in crate::ui) fn cache_notice(
        &self,
        width: Pixels,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let session = self.controller.active()?;
        let expiry = self.cache_expiry()?;
        let used = self.controller.tray_context().usage.used?;
        if !show_notice(
            expiry,
            now_ms(),
            used,
            self.dismissed_cache.get(&session.id).copied(),
        ) || session.archived
            || session.state.is_active()
            || self.pending_count() > 0
            || self.controller.preparing_checkout(session.id)
        {
            return None;
        }
        let id = session.id;
        let theme = cx.theme();
        Some(
            div()
                .id("expired-cache-notice")
                .occlude()
                .absolute()
                .right(px(8.))
                .bottom_full()
                .mb(px(10.))
                .w(px(330.).min((width - px(16.)).max(px(0.))))
                .flex()
                .items_start()
                .gap(px(10.))
                .py(px(12.))
                .pl(px(14.))
                .pr(px(8.))
                .rounded(px(12.))
                .bg(theme.popover)
                .text_color(theme.foreground)
                .shadow(palette::card_shadow(cx))
                .child(
                    app_icon(TIMER)
                        .mt(px(2.))
                        .size(px(16.))
                        .text_color(theme.warning)
                        .flex_shrink_0(),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .text_size(px(13.))
                                .line_height(px(20.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("提示缓存{}", expired_label(expiry))),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(theme.muted_foreground)
                                .child(reread(expiry, Some(used))),
                        ),
                )
                .child(
                    Button::new("dismiss-cache-notice")
                        .focus_ring(false)
                        .ghost()
                        .xsmall()
                        .compact()
                        .accessibility_label("关闭缓存提示")
                        .tooltip("关闭提示")
                        .child(app_icon("icons/hugeicons/close.svg").size(px(14.)))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.dismissed_cache.insert(id, expiry.requested_ms);
                            cx.notify();
                        })),
                ),
        )
    }
}

fn show_notice(cache: CacheExpiry, now: u64, used: u64, closed: Option<u64>) -> bool {
    used >= 20_000 && closed != Some(cache.requested_ms) && cache.phase(now) == CachePhase::Expired
}

fn expired_label(cache: CacheExpiry) -> &'static str {
    if cache.estimated {
        "可能已过期"
    } else {
        "已过期"
    }
}

fn reread(cache: CacheExpiry, used: Option<u64>) -> String {
    let condition = if cache.estimated {
        "如果缓存已过期，"
    } else {
        ""
    };
    let volume = used.map_or_else(
        || "当前上下文".into(),
        |n| format!("约 {} token", number(n)),
    );
    format!("{condition}下一条消息会按正常输入价格重新读取{volume}。")
}

fn countdown(ms: u64) -> String {
    let s = ms.div_ceil(1000);
    format!("{}:{:02}", s / 60, s % 60)
}

fn next_tick(left: u64) -> Option<u64> {
    // Change exactly when the rounded countdown label or the final phase changes.
    if left == 0 {
        return None;
    }
    let unit = if left > 5 * MINUTE { MINUTE } else { 1000 };
    Some(((left - 1) % unit) + 1)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct MeterProps {
    expiry: CacheExpiry,
    running: bool,
    compact: bool,
    used: Option<u64>,
}

#[derive(IntoElement)]
struct CacheControl {
    session: Uuid,
    owner: WeakEntity<App>,
    props: MeterProps,
}

impl RenderOnce for CacheControl {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let meter = w.use_keyed_state(
            SharedString::from(format!("cache-meter-{}", self.session)),
            cx,
            |_, _| CacheMeter {
                owner: self.owner,
                props: self.props,
                tick: None,
            },
        );
        if meter.read(cx).props != self.props {
            meter.update(cx, |m, cx| {
                if m.props.expiry != self.props.expiry {
                    m.tick = None;
                }
                m.props = self.props;
                cx.notify();
            });
        }
        meter
    }
}

struct CacheMeter {
    owner: WeakEntity<App>,
    props: MeterProps,
    tick: Option<Task<()>>,
}

impl Render for CacheMeter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let MeterProps {
            expiry,
            running,
            compact,
            ..
        } = self.props;
        let now = now_ms();
        let left = expiry.left(now);
        if self.tick.is_none()
            && let Some(ms) = next_tick(left)
        {
            self.tick = Some(cx.spawn(async move |weak, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(ms))
                    .await;
                let _ = weak.update(cx, |meter, cx| {
                    meter.tick = None;
                    if expiry.phase(now_ms()) == CachePhase::Expired {
                        let _ = meter.owner.update(cx, |app, cx| {
                            if let Some(panel) = &app.model_panel {
                                panel.update(cx, |_, cx| cx.notify());
                            }
                            cx.notify();
                        });
                    }
                    cx.notify();
                });
            }));
        }
        let label = if left == 0 {
            expired_label(expiry).to_owned()
        } else {
            format!(
                "{}{}",
                if expiry.estimated { "约 " } else { "" },
                countdown(left)
            )
        };
        let title = format!("提示缓存 · {label}");
        let button = bar_button("composer-cache", "提示缓存", compact, cx)
            .flex_shrink_0()
            .accessibility_label(title.clone())
            .tooltip(title)
            .when(expiry.phase(now) == CachePhase::Ending && !running, |b| {
                b.text_color(cx.theme().warning)
            })
            .child(
                tokens::button_row(tokens::TEXT_CAPTION, tokens::BAR_GAP)
                    .font_features(tabular_numbers())
                    .child(app_icon(TIMER).size(tokens::ICON_SM))
                    .when(!compact, |b| b.child(label)),
            );
        let meter = cx.weak_entity();
        Popover::new("prompt-cache-details")
            .anchor(Anchor::BottomRight)
            .offset(px(8.))
            .p_0()
            .trigger(button)
            .content(move |_, w, cx| {
                w.use_keyed_state("prompt-cache-panel", cx, |_, cx| {
                    let changes = meter
                        .upgrade()
                        .map(|m| cx.observe(&m, |_, _, cx| cx.notify()));
                    CachePanel {
                        meter: meter.clone(),
                        _changes: changes,
                    }
                })
            })
    }
}

struct CachePanel {
    meter: WeakEntity<CacheMeter>,
    _changes: Option<Subscription>,
}

impl Render for CachePanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(meter) = self.meter.upgrade() else {
            return div();
        };
        let MeterProps { expiry, used, .. } = meter.read(cx).props;
        let left = expiry.left(now_ms());
        let time = i64::try_from(expiry.requested_ms)
            .ok()
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string());
        let prefix = if expiry.estimated { "约" } else { "" };
        let ttl = if expiry.ttl_ms == 60 * MINUTE {
            "1 小时".into()
        } else {
            format!("{} 分钟", expiry.ttl_ms / MINUTE)
        };
        let muted = cx.theme().muted_foreground;
        let line = if left == 0 {
            expired_label(expiry).to_owned()
        } else {
            let context = used
                .map(|n| format!(" · 上下文 {} tokens", number(n)))
                .unwrap_or_default();
            format!("{prefix}剩 {}{context}", countdown(left))
        };
        div()
            .w(px(280.).min((w.viewport_size().width - px(16.)).max(px(0.))))
            .flex()
            .flex_col()
            .gap(px(4.))
            .pt(px(14.))
            .px(px(16.))
            .pb(px(12.))
            .text_size(px(13.))
            .line_height(px(20.))
            .text_color(cx.theme().foreground)
            .font_features(tabular_numbers())
            .child(arc(left as f32 / expiry.ttl_ms as f32, cx))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("提示缓存"))
            .child(div().text_color(muted).child(line))
            .child(
                div()
                    .mt(px(4.))
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(muted)
                    .child(if left == 0 {
                        reread(expiry, used)
                    } else {
                        "缓存有效时，下一次请求可以复用已有的上下文。".into()
                    }),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(px(12.))
                    .mt(px(8.))
                    .pt(px(8.))
                    .border_t(px(0.5))
                    .border_color(cx.theme().border)
                    .text_size(px(12.))
                    .text_color(muted)
                    .children(time.map(|time| div().child(format!("上次请求 {time}"))))
                    .child(format!("{prefix}有效 {ttl}")),
            )
    }
}

fn arc(share: f32, cx: &gpui_kit::App) -> impl IntoElement {
    let (track, ink) = (cx.theme().secondary, cx.theme().foreground);
    canvas(
        |_, _, _| (),
        move |b, _, w, _| {
            let radius = px(26.);
            let center = b.origin + point(px(32.), px(32.));
            let start = center - point(radius, px(0.));
            let stroke = px(5.);
            for (fraction, color) in [(1., track), (share, ink)] {
                if fraction <= 0. {
                    continue;
                }
                let angle = fraction * std::f32::consts::PI;
                let end = center - point(radius * angle.cos(), radius * angle.sin());
                let mut path = PathBuilder::stroke(stroke);
                path.move_to(start);
                path.arc_to(point(radius, radius), px(0.), false, true, end);
                if let Ok(path) = path.build() {
                    w.paint_path(path, color);
                    for p in [start, end] {
                        let cap =
                            Bounds::new(p - point(stroke / 2., stroke / 2.), size(stroke, stroke));
                        w.paint_quad(fill(cap, color).corner_radii(stroke / 2.));
                    }
                }
            }
        },
    )
    .w(px(64.))
    .h(px(36.))
    .mb(px(4.))
}

#[cfg(test)]
mod tests {
    use super::{CacheExpiry, MINUTE, countdown, next_tick, show_notice};
    #[test]
    fn countdown_and_notice_follow_the_request_that_expired() {
        let mut cache = CacheExpiry {
            requested_ms: 100,
            ttl_ms: 5 * MINUTE,
            estimated: true,
        };
        let expiry = cache.requested_ms + cache.ttl_ms;
        assert_eq!(countdown(1), "0:01");
        assert_eq!(countdown(60_001), "1:01");
        assert_eq!(next_tick(0), None);
        assert_eq!(next_tick(5 * MINUTE + 1234), Some(1234));
        assert_eq!(next_tick(5 * MINUTE), Some(1000));
        assert_eq!(next_tick(350), Some(350));
        assert!(!show_notice(cache, expiry - 1, 50_000, None));
        assert!(!show_notice(cache, expiry, 19_999, None));
        assert!(show_notice(cache, expiry, 20_000, None));
        assert!(!show_notice(cache, expiry, 20_000, Some(100)));
        cache.requested_ms += 1;
        assert!(show_notice(cache, expiry + 1, 20_000, Some(100)));
    }
}
