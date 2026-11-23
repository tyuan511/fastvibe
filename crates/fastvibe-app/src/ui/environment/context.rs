//! The context meter uses the most recent request; its separate session footer uses accounting totals.
mod breakdown;
mod field;
mod placement;
use super::*;
use fastvibe_app::controller::LiveContextRead;
use fastvibe_app::presentation::{
    ContextUsage, rate_limit_label, rate_limit_reached, warning_limit_for_model,
};
use fastvibe_core::{
    harness::model::RateLimit,
    repository::{ReportedUsage, ViewCursor},
};
use field::{capacity_caption, cell_owners, part_caption, token_figure};
use gpui_kit::{base::Popover, component::ThemeStyled as _};
pub(super) use placement::ContextAnchor;

const CELLS: usize = 216;

pub(super) fn context_color(share: f64, cx: &gpui_kit::App) -> Hsla {
    // Match the rounded percentage next to the meter, including at a level boundary.
    match (share * 100.).round() as u64 {
        95.. => cx.theme().danger,
        80..95 => cx.theme().warning,
        50..80 => cx.theme().info,
        _ => cx.theme().success,
    }
}

fn disc(share: Option<f64>, cx: &gpui_kit::App) -> impl IntoElement {
    let color = share
        .map(|n| context_color(n, cx))
        .unwrap_or(cx.theme().muted_foreground);
    let fraction = share.unwrap_or(0.).clamp(0., 1.) as f32;
    div()
        .size(px(14.))
        .flex_shrink_0()
        .flex()
        .justify_center()
        .items_center()
        .child(
            div()
                .size(px(13.))
                .rounded_full()
                .bg(color.opacity(if cx.theme().is_dark() { 0.24 } else { 0.16 }))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, w, _| {
                            if fraction == 0. {
                                return;
                            }
                            let center = bounds.center();
                            let radius = bounds.size.width * 0.5;
                            if fraction >= 1. {
                                w.paint_quad(fill(bounds, color).corner_radii(radius));
                                return;
                            }
                            let angle = fraction * std::f32::consts::TAU;
                            let mut path = PathBuilder::fill();
                            path.move_to(center);
                            path.line_to(point(center.x, center.y - radius));
                            path.arc_to(
                                point(radius, radius),
                                px(0.),
                                fraction > 0.5,
                                true,
                                point(
                                    center.x + radius * angle.sin(),
                                    center.y - radius * angle.cos(),
                                ),
                            );
                            path.close();
                            if let Ok(path) = path.build() {
                                w.paint_path(path, color);
                            }
                        },
                    )
                    .m(px(1.))
                    .size(px(11.)),
                ),
        )
}

// Only wake the composer when a displayed window actually expires.
#[derive(IntoElement)]
struct ContextDisc {
    owner: WeakEntity<App>,
    fraction: Option<f64>,
    expires: Option<u64>,
}

impl RenderOnce for ContextDisc {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        if let Some(expires) = self.expires {
            let _timer = w.use_keyed_state(
                SharedString::from(format!("limit-expiry-{expires}")),
                cx,
                |_, cx| {
                    cx.spawn(async move |_, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(expires.saturating_sub(now_ms())))
                            .await;
                        let _ = self.owner.update(cx, |app, cx| {
                            app.plan_usage.revision += 1;
                            cx.notify();
                        });
                    })
                },
            );
        }
        disc(self.fraction, cx)
    }
}

fn limit_color(r: &RateLimit, cx: &gpui_kit::App) -> Hsla {
    let used = r.used_percent.unwrap_or(0.).round();
    if rate_limit_reached(r) || used >= 90. {
        cx.theme().danger
    } else if used >= 70. {
        cx.theme().warning
    } else {
        cx.theme().info
    }
}

impl App {
    pub(in crate::ui) fn refresh_live_context(&mut self, cx: &mut Context<Self>) {
        for read in self
            .controller
            .due_live_context_reads(std::time::Instant::now(), now_ms())
        {
            let LiveContextRead {
                key,
                sequence,
                requested_ms,
                result,
            } = read;
            let session = key.source.session;
            self.notify_live_context(session, false, cx);
            cx.spawn(async move |owner, cx| {
                let report = match result {
                    Ok(read) => read
                        .recv()
                        .await
                        .unwrap_or_else(|_| Err("读取期间会话已关闭".into())),
                    Err(error) => Err(error),
                };
                let _ = owner.update(cx, |app, cx| {
                    app.controller.finish_live_context(
                        key,
                        sequence,
                        requested_ms,
                        report,
                        std::time::Instant::now(),
                    );
                    app.notify_live_context(session, true, cx);
                });
            })
            .detach();
        }
    }

    fn notify_live_context(&mut self, session: Uuid, stored: bool, cx: &mut Context<Self>) {
        if self.controller.snapshot.active_session == Some(session) {
            self.plan_usage.revision += 1;
            cx.notify();
        }
        for peer in self
            .panes
            .peers()
            .filter(|p| p.read(cx).controller.snapshot.active_session == Some(session))
            .cloned()
            .collect::<Vec<_>>()
        {
            peer.update(cx, |peer, cx| {
                if stored {
                    let _ = peer.controller.reload_context_snapshot();
                }
                peer.plan_usage.revision += 1;
                cx.notify();
            });
        }
    }

    pub(super) fn context_meter(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let reading = self.controller.tray_context();
        let fraction = reading.usage.share();
        let limits = self.plan_limits(now_ms());
        let expires = limits
            .iter()
            .filter_map(|r| r.resets_at)
            .map(|s| (s * 1000.).ceil() as u64)
            .min();
        let catalog = self.controller.catalogs();
        let models = catalog
            .get(&self.picker_harness())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let model = self
            .controller
            .active()
            .and_then(|s| (s.model != "default").then_some(s.model.as_str()))
            .or(reading.model);
        let warning = warning_limit_for_model(&limits, model, models);
        let mut button = bar_button("composer-context", "查看上下文用量", compact, cx)
            .max_w(if compact { px(108.) } else { px(216.) });
        let mut content = tokens::button_row(tokens::TEXT_CAPTION, tokens::BAR_GAP)
            .font_features(tabular_numbers());
        if let Some(limit) = warning {
            let percent = limit
                .used_percent
                .map(|v| format!(" {:.0}%", v.round()))
                .unwrap_or_default();
            let caption = format!("{}{percent}", rate_limit_label(limit));
            let color = limit_color(limit, cx);
            button = button.tooltip(format!("查看上下文用量 · {caption}"));
            content = content.child(
                div()
                    .min_w_0()
                    .truncate()
                    .rounded(tokens::RADIUS_SM)
                    .px(px(5.))
                    .line_height(px(18.))
                    .text_size(tokens::TEXT_MICRO)
                    .bg(color.opacity(if cx.theme().is_dark() { 0.24 } else { 0.16 }))
                    .text_color(color)
                    .child(caption),
            );
        }
        let (_, context_error) = self.controller.live_context_status();
        let approximate = context_error.is_some() && self.controller.measured_context().is_some();
        let percent = fraction.map(|n| {
            format!(
                "{}{:.0}%",
                if approximate { "≈" } else { "" },
                (n * 100.).round()
            )
        });
        if approximate {
            button = button.tooltip("更新失败，显示上次的上下文用量");
        }
        if let Some(p) = &percent {
            button = button.accessibility_label(format!("查看上下文用量 · 已用 {p}"));
        }
        content = content
            .child(ContextDisc {
                owner: cx.weak_entity(),
                fraction,
                expires,
            })
            .when(percent.is_some() || !compact, |b| {
                b.child(div().flex_shrink_0().child(match (percent, compact) {
                    (Some(p), false) => format!("上下文 {p}"),
                    (Some(p), true) => p,
                    _ => "上下文".into(),
                }))
            });
        button = button.child(content);
        let owner = cx.entity();
        let anchor = self.plan_usage.context_anchor.clone();
        let placement = anchor.get().placement();
        let open = self.plan_usage.open;
        let popup = Popover::new("context-usage-details")
            .anchor(Anchor::BottomRight)
            .offset(placement::GAP)
            .when_some(placement, |popup, placement| {
                popup.within(placement.boundary)
            })
            .open(open && placement.is_some())
            .trigger(button)
            .on_open_change(cx.listener(|app, open, _, cx| {
                if !open || app.plan_usage.context_anchor.get().placement().is_some() {
                    app.set_plan_open(*open, cx);
                }
            }))
            .content(move |_, w, cx| {
                let Some(placement) = placement else {
                    return div().into_any_element();
                };
                let panel = w.use_keyed_state("context-usage-panel", cx, |_, cx| {
                    let key = |app: &App| {
                        (
                            app.controller.view.as_ref().map(|v| v.cursor),
                            app.controller.context_key(),
                            app.controller.active().map(|s| {
                                (
                                    s.harness,
                                    s.model.clone(),
                                    s.working_directory.clone(),
                                    s.binding.clone(),
                                )
                            }),
                            app.plan_usage.revision,
                        )
                    };
                    let mut last = key(owner.read(cx));
                    let changes = cx.observe(&owner, move |panel: &mut ContextPanel, app, cx| {
                        let next = key(app.read(cx));
                        if next != last {
                            if next.0.map(|v| v.session_id) != last.0.map(|v| v.session_id)
                                || next.2 != last.2
                            {
                                panel.hot = None;
                            }
                            last = next;
                            cx.notify();
                        }
                    });
                    ContextPanel {
                        app: owner.downgrade(),
                        width: placement.viewport.width,
                        breakdown: Default::default(),
                        hot: None,
                        totals: None,
                        tick: None,
                        _changes: changes,
                    }
                });
                if panel.read(cx).width != placement.viewport.width {
                    panel.update(cx, |panel, cx| {
                        panel.width = placement.viewport.width;
                        cx.notify();
                    });
                }
                div()
                    .id("context-scroll")
                    .w(placement.viewport.width)
                    .max_h(placement.viewport.height)
                    .flex()
                    .flex_col()
                    .popover_style(cx)
                    .overflow_y_scroll()
                    .child(panel)
                    .into_any_element()
            });
        let owner = cx.weak_entity();
        div()
            .on_children_prepainted(move |bounds, w, cx| {
                let Some(&trigger) = bounds.first() else {
                    return;
                };
                let pane = w
                    .content_mask()
                    .bounds
                    .intersect(&Bounds::new(Point::default(), w.viewport_size()));
                let measured = ContextAnchor { pane, trigger };
                if anchor.replace(measured) != measured && open {
                    let owner = owner.clone();
                    w.defer(cx, move |_, cx| {
                        let _ = owner.update(cx, |app, cx| {
                            if app.plan_usage.open
                                && app.plan_usage.context_anchor.get().placement().is_none()
                            {
                                app.set_plan_open(false, cx);
                            }
                            cx.notify();
                        });
                    });
                }
            })
            .child(popup)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Category(usize),
    Used,
    Free,
}

struct ContextPanel {
    app: WeakEntity<App>,
    width: Pixels,
    breakdown: breakdown::Breakdown,
    hot: Option<Part>,
    totals: Option<(ViewCursor, ReportedUsage)>,
    tick: Option<Task<()>>,
    _changes: Subscription,
}

pub(super) fn number(n: u64) -> String {
    let s = n.to_string();
    let mut groups = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            groups.push(',');
        }
        groups.push(ch);
    }
    groups
}

impl ContextPanel {
    fn caption(&self, text: String, cx: &Context<Self>) -> Div {
        // The summary spans the card edges below the inset graph and its rows.
        div()
            .mt(px(6.))
            .mx(px(-14.))
            .pl(px(16.))
            .pr(px(8.))
            .h(px(44.))
            .flex()
            .items_center()
            .border_t(px(0.5))
            .border_color(cx.theme().border)
            .text_color(cx.theme().muted_foreground)
            .child(div().min_w_0().truncate().child(text))
    }

    fn hover(&mut self, part: Option<Part>, cx: &mut Context<Self>) {
        if self.hot != part {
            self.hot = part;
            cx.notify();
        }
    }

    fn cells(
        &self,
        cells: [Part; CELLS],
        colors: &[Hsla],
        columns: u16,
        hot: Option<Part>,
        cx: &Context<Self>,
    ) -> Div {
        let mut grid = div()
            .id("context-cells")
            .grid()
            .grid_cols(columns)
            .gap(px(2.))
            .w_full()
            .on_hover(cx.listener(|this, inside, _, cx| {
                if !inside {
                    this.hover(None, cx);
                }
            }));
        for (i, part) in cells.into_iter().enumerate() {
            let color = match part {
                Part::Category(index) => colors[index],
                Part::Used => cx.theme().muted_foreground,
                Part::Free => cx.theme().border,
            };
            let bg = if part != Part::Free && hot.is_some_and(|hot| hot != part) {
                color.opacity(0.25)
            } else {
                color
            };
            grid = grid.child(
                div()
                    .id(("context-cell", i))
                    .w_full()
                    .aspect_square()
                    .rounded(px(2.))
                    .bg(bg)
                    .on_hover(cx.listener(move |this, inside, _, cx| {
                        if *inside {
                            this.hover((part != Part::Free).then_some(part), cx);
                        }
                    })),
            );
        }
        div().child(grid)
    }

    fn used_row(
        &self,
        title: &'static str,
        n: u64,
        hot: Option<Part>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        div()
            .id("used-context")
            .h(px(24.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(6.))
            .when(hot == Some(Part::Used), |s| s.bg(cx.theme().accent))
            .hover(|s| s.bg(cx.theme().accent))
            .child(
                div()
                    .size(px(8.))
                    .rounded(px(2.))
                    .bg(cx.theme().muted_foreground),
            )
            .child(div().flex_1().child(title))
            .child(
                div()
                    .id("used-context-value")
                    .child(token_figure(n, false))
                    .tooltip(move |_, cx| {
                        cx.new(|_| Tooltip::new(format!("{} tokens", number(n))))
                            .into()
                    }),
            )
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                if *inside || this.hot == Some(Part::Used) {
                    this.hover(inside.then_some(Part::Used), cx);
                }
            }))
    }
}

impl Render for ContextPanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = self.width;
        let frame = div()
            .id("context-report")
            .w(width)
            .flex_shrink_0()
            .flex()
            .flex_col()
            .text_size(px(12.))
            .font_features(tabular_numbers())
            .line_height(px(18.));
        let Some(owner) = self.app.upgrade() else {
            return frame;
        };
        self.update_report(&owner, cx);
        self.update_category_focus(&owner, w, cx);
        let app = owner.read(cx);
        let harness = app.picker_harness();
        let view = app.controller.view.as_ref();
        let reading = app.controller.tray_context();
        let snapshot = app.controller.measured_context();
        let report = snapshot.map(|s| &s.report);
        let measured = report.and_then(breakdown::Measured::new);
        let usage = measured
            .as_ref()
            .map_or(reading.usage, |measured| ContextUsage {
                used: Some(measured.used),
                window: Some(measured.report.window),
            });
        let model = measured
            .as_ref()
            .and_then(|m| m.report.model.as_deref())
            .or(reading.model);
        let fraction = usage.share();
        let muted = cx.theme().muted_foreground;
        let mut card = div()
            .flex_shrink_0()
            .px(px(14.))
            .pt(px(12.))
            .pb(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::MEDIUM)
                            .child("上下文窗口"),
                    )
                    .when_some(model, |row, model| {
                        row.child(
                            div()
                                .min_w_0()
                                .max_w(width * if width <= px(310.) { 0.42 } else { 0.62 })
                                .truncate()
                                .rounded(crate::ui::tokens::RADIUS_SM)
                                .px(px(6.))
                                .flex()
                                .gap(px(4.))
                                .items_center()
                                .child(palette::harness_mark(harness, px(12.), cx))
                                .bg(cx.theme().secondary)
                                .text_size(px(11.))
                                .child(div().min_w_0().truncate().child(model.to_owned())),
                        )
                    }),
            );
        let live = app.controller.context_key().is_some_and(|key| key.live);
        let (live_pending, live_error) = app.controller.live_context_status();
        let status = self.report_status(
            report.is_some(),
            live,
            live_pending,
            live_error.as_deref(),
            cx,
        );
        let columns = if width <= px(310.) { 24 } else { 36 };
        if usage.used.is_some() || usage.window.is_some() {
            let used = usage
                .used
                .map(|n| token_figure(n, false))
                .unwrap_or_else(|| "—".into());
            let cap = usage
                .window
                .map(|n| format!("共 {} tokens", token_figure(n, true)))
                .unwrap_or_else(|| "容量未上报".into());
            card = card.child(
                div()
                    .id("context-figure")
                    .mt(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when_some(usage.used.zip(usage.window), |row, (used, cap)| {
                        row.tooltip(move |_, cx| {
                            cx.new(|_| {
                                Tooltip::new(format!(
                                    "已用 {} / {} tokens",
                                    number(used),
                                    number(cap)
                                ))
                            })
                            .into()
                        })
                    })
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(used),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(muted)
                            .child(cap),
                    )
                    .when_some(fraction, |row, f| {
                        let (ink, bg) = if f >= 0.8 {
                            let color = if f >= 0.95 {
                                cx.theme().danger
                            } else {
                                cx.theme().warning
                            };
                            (color, color.opacity(0.13))
                        } else {
                            (cx.theme().muted_foreground, cx.theme().secondary)
                        };
                        row.child(
                            div()
                                .flex_shrink_0()
                                .rounded(crate::ui::tokens::RADIUS_SM)
                                .line_height(px(20.))
                                .px(px(6.))
                                .bg(bg)
                                .text_color(ink)
                                .child(format!("{:.0}%", (100. * f).round())),
                        )
                    }),
            );
            if measured.is_none()
                && let (Some(used), Some(cap)) = (usage.used, usage.window.filter(|n| *n > 0))
            {
                let caption = match self.hot {
                    Some(Part::Used) => part_caption("已用上下文", used, cap),
                    _ => capacity_caption(used, cap, cap.saturating_sub(used)),
                };
                let cells = cell_owners(cap, [(Part::Used, used)]);
                card = card
                    .child(
                        div()
                            .mt(px(10.))
                            .child(self.cells(cells, &[], columns, self.hot, cx)),
                    )
                    .child(
                        div()
                            .mt(px(10.))
                            .child(self.used_row("已用上下文", used, self.hot, cx)),
                    )
                    .child(self.caption(caption, cx));
            }
        } else if status.is_none() && report.is_none() {
            card = card.child(
                div()
                    .py(px(8.))
                    .text_color(muted)
                    .child("当前会话尚无上下文用量数据。"),
            );
        }
        if let Some(snapshot) = snapshot {
            let stale = !app
                .controller
                .context_key()
                .is_some_and(|key| key.same_request(&snapshot.key));
            card = card.child(self.measured_rows(&snapshot.report, measured.as_ref(), columns, cx));
            if self.report_refreshing() {
                card = card.opacity(0.6);
            }
            if stale && status.is_none() {
                card = card.child(div().text_color(muted).child("上次读取的明细"));
            }
        }
        card = card.children(status);
        let mut frame = frame.child(card);
        if let Some(v) = view {
            if self.totals.as_ref().is_none_or(|(key, _)| *key != v.cursor) {
                self.totals = Some((v.cursor, v.reported_usage()));
            }
            let totals = &self.totals.as_ref().unwrap().1;
            if totals.tokens.total.is_some() || totals.cost_usd.is_some() {
                let detail = transcript::tokens(&totals.tokens);
                frame = frame.child(
                    div()
                        .id("context-session-usage")
                        .border_t(px(0.5))
                        .border_color(cx.theme().border)
                        .px(px(14.))
                        .h(px(36.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().flex_1().child("会话用量"))
                        .when_some(totals.tokens.total, |r, n| {
                            r.child(format!("{} tokens", number(n)))
                        })
                        .when_some(totals.cost_usd, |r, cost| r.child(format!("· ${cost:.4}")))
                        .when(!detail.is_empty(), |r| {
                            r.tooltip(move |_, cx| cx.new(|_| Tooltip::new(detail.clone())).into())
                        }),
                );
            }
        }
        let now = now_ms();
        let limits = app.plan_limits(now);
        let delay = plan_usage::next_tick(&limits, now);
        if let Some(section) = plan_usage::section(app, &limits, now, self.app.clone(), cx) {
            frame = frame.child(section);
        }
        if self.tick.is_none()
            && let Some(delay) = delay
        {
            self.tick = Some(cx.spawn(async move |panel, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
                let _ = panel.update(cx, |panel, cx| {
                    panel.tick = None;
                    cx.notify();
                });
            }));
        }
        frame
    }
}
