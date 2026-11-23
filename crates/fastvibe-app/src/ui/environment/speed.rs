//! The tray shows the latest request. The popover calculates rates from summed tokens and time.
use super::context::number;
use super::*;
use fastvibe_core::{
    harness::speed::{RECENT_READINGS, SpeedSample, SpeedTotals, TurnSpeed},
    repository::SessionView,
};
use gpui_kit::component::popover::Popover;

fn measure(n: f64) -> String {
    if n >= 10. {
        number(n.round() as u64)
    } else {
        format!("{:.1}", (n * 10.).round() / 10.)
            .trim_end_matches(".0")
            .to_owned()
    }
}

fn rate(value: f64, approximate: bool) -> String {
    format!("{}{}", if approximate { "约 " } else { "" }, measure(value))
}

fn readings(view: &SessionView) -> impl DoubleEndedIterator<Item = &TurnSpeed> {
    view.runs
        .iter()
        .filter_map(|r| r.view.output_speed.as_ref())
}

struct Report {
    last: SpeedSample,
    recent: Vec<SpeedSample>,
    turn: SpeedTotals,
    session: SpeedTotals,
}

impl Report {
    fn from_view(view: &SessionView) -> Option<Self> {
        let latest = readings(view).next_back()?;
        let mut session = SpeedTotals::default();
        for turn in readings(view) {
            session.accumulate(turn.totals);
        }
        let mut recent: Vec<_> = readings(view)
            .rev()
            .flat_map(|t| t.recent.iter().rev().copied())
            .take(RECENT_READINGS)
            .collect();
        let last = *recent.first()?;
        recent.reverse();
        Some(Self {
            last,
            recent,
            turn: latest.totals,
            session,
        })
    }

    fn panel(self, window: &Window, cx: &gpui_kit::App) -> Div {
        let ink = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let last = self.last;
        let unit = |ms| format!("{} 秒", measure(ms as f64 / 1000.));
        let row = |label, value| {
            div()
                .flex()
                .justify_between()
                .gap(px(16.))
                .child(div().text_color(muted).child(label))
                .child(div().text_right().child(value))
        };
        let average = |total: SpeedTotals| {
            format!(
                "{} tok/s · {} 次请求",
                rate(total.rate(), total.approximate_requests > 0),
                number(total.requests)
            )
        };

        let mut bars = div()
            .grid()
            .grid_cols(RECENT_READINGS as u16)
            .items_end()
            .gap(px(3.))
            .h(px(34.))
            .mt(px(10.));
        let peak = self.recent.iter().map(|s| s.rate()).fold(0., f64::max);
        for (i, s) in self.recent.iter().enumerate() {
            let height = (s.rate() / peak).clamp(0.12, 1.) as f32;
            let opacity = if i + 1 < self.recent.len() {
                0.12
            } else if s.approximate {
                0.45
            } else {
                1.
            };
            bars = bars.child(
                div()
                    .rounded(px(2.))
                    .h(px(34. * height))
                    .bg(ink.opacity(opacity)),
            );
        }

        div()
            .w(px(280.).min((window.viewport_size().width - px(16.)).max(px(0.))))
            .px(px(16.))
            .pt(px(14.))
            .pb(px(12.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_size(px(13.))
            .font_features(tabular_numbers())
            .text_color(ink)
            .child(div().font_weight(FontWeight::SEMIBOLD).child("输出速度"))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(4.))
                    .mt(px(6.))
                    .child(
                        div()
                            .text_size(px(28.))
                            .line_height(px(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(rate(last.rate(), last.approximate)),
                    )
                    .child(div().text_color(muted).child("tok/s")),
            )
            .child(div().text_color(muted).child(format!(
                "最近一次请求 · {} tokens，{}{}",
                number(last.tokens),
                if last.approximate {
                    "从发出算用时 "
                } else {
                    "用时 "
                },
                unit(last.elapsed_ms)
            )))
            .child(bars)
            .child(
                div()
                    .mt(px(2.))
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(format!("最近 {} 次请求", self.recent.len())),
            )
            .child(
                div()
                    .mt(px(10.))
                    .pt(px(10.))
                    .border_t(px(0.5))
                    .border_color(cx.theme().border)
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .when_some(last.first_token_ms, |rows, ms| {
                        rows.child(row("首 token", unit(ms)))
                    })
                    .child(row("本轮", average(self.turn)))
                    .child(row("本会话", average(self.session))),
            )
            .child(div().mt(px(6.)).text_size(px(12.)).text_color(muted).child(
                "速度按输出 token 数和接收耗时计算。标有「约」的读数包含请求发出后的等待时间。",
            ))
    }
}

impl App {
    pub(super) fn speed_button(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let view = self.controller.view.as_ref()?;
        let last = readings(view).next_back()?.recent.last()?;
        let value = rate(last.rate(), last.approximate);
        let button = bar_button("composer-speed", "输出速度", false, cx)
            .flex_shrink_0()
            .accessibility_label(format!("输出速度 · 每秒 {value} tokens"))
            .child(
                tokens::button_row(tokens::TEXT_CAPTION, tokens::BAR_GAP)
                    .font_features(tabular_numbers())
                    .child(app_icon("icons/hugeicons/dashboard-speed.svg").size(tokens::ICON_SM))
                    .child(format!("{value} tok/s")),
            );
        let owner = cx.weak_entity();
        Some(
            div().flex_shrink_0().child(
                Popover::new("output-speed-details")
                    .anchor(Anchor::BottomRight)
                    .offset(px(8.))
                    .p_0()
                    .trigger(button)
                    .content(move |_, window, cx| {
                        owner
                            .upgrade()
                            .and_then(|app| {
                                Report::from_view(app.read(cx).controller.view.as_ref()?)
                            })
                            .map(|r| r.panel(window, cx))
                            .unwrap_or_else(div)
                    }),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        RECENT_READINGS, Report, SessionView, SpeedSample, SpeedTotals, TurnSpeed, measure, rate,
    };
    use fastvibe_core::{
        harness::{HarnessId, model::ViewState},
        repository::{RunView, ViewCursor},
    };
    use uuid::Uuid;

    #[test]
    fn chart_keeps_twelve_readings_but_averages_include_earlier_requests() {
        let run = |tokens: u64, requests: u64, ms: u64, approx: bool| RunView {
            directory: None,
            requested_model: "default".into(),
            run_id: Uuid::new_v4(),
            harness: HarnessId::Codex,
            started_ms: None,
            assistant_ms: None,
            finished_ms: None,
            view: ViewState {
                output_speed: Some(TurnSpeed {
                    totals: SpeedTotals {
                        tokens: tokens * requests,
                        elapsed_ms: ms * requests,
                        requests,
                        approximate_requests: if approx { requests } else { 0 },
                    },
                    recent: vec![
                        SpeedSample {
                            tokens,
                            elapsed_ms: ms,
                            approximate: approx,
                            first_token_ms: None
                        };
                        (requests as usize).min(RECENT_READINGS)
                    ],
                }),
                ..Default::default()
            },
        };
        let mut view = SessionView {
            cursor: ViewCursor {
                session_id: Uuid::new_v4(),
                sequence: 1,
            },
            runs: vec![],
        };
        assert!(Report::from_view(&view).is_none());
        view.runs.push(run(100, 14, 500, true));
        view.runs.push(run(200, 3, 2000, false));
        let mut idle = run(0, 0, 0, false);
        idle.view.output_speed = None;
        view.runs.push(idle);
        let report = Report::from_view(&view).unwrap();
        assert_eq!(report.recent.len(), 12);
        assert!(report.recent[..9].iter().all(|s| s.approximate));
        assert!(report.recent[9..].iter().all(|s| !s.approximate));
        assert_eq!(report.last.rate(), 100.);
        assert_eq!(report.turn.requests, 3);
        assert_eq!(report.session.tokens, 2_000);
        assert_eq!(report.session.elapsed_ms, 13_000);
        assert_eq!(report.session.requests, 17);
        assert_eq!(report.session.approximate_requests, 14);
        assert_eq!(rate(report.session.rate(), true), "约 154");
        assert_eq!(measure(7.83), "7.8");
        assert_eq!(measure(8.), "8");
        assert_eq!(measure(1000.7), "1,001");
    }
}
