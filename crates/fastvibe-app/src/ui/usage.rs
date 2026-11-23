use super::workspace::{empty, number, section_title, subtle};
use super::*;
use chrono::{Days, Local, NaiveDate, Timelike};
use fastvibe_core::repository::UsageSample;
use gpui_kit::component::FocusableExt;
use gpui_kit::component::Selectable;
use std::collections::BTreeMap;

struct UsageBuckets {
    days: BTreeMap<NaiveDate, usize>,
    hours: [usize; 24],
    runs: usize,
    sessions: HashSet<Uuid>,
    models: BTreeMap<String, u64>,
    tokens: Option<u64>,
    cost: Option<f64>,
}
fn buckets(
    samples: &[UsageSample],
    project: Option<Uuid>,
    since: Option<NaiveDate>,
    day: Option<NaiveDate>,
) -> UsageBuckets {
    let mut data = UsageBuckets {
        days: Default::default(),
        hours: [0; 24],
        runs: 0,
        sessions: Default::default(),
        models: Default::default(),
        tokens: None,
        cost: None,
    };
    for s in samples
        .iter()
        .filter(|s| project.is_none_or(|p| p == s.project_id))
    {
        let when = s
            .started_ms
            .and_then(|t| i64::try_from(t).ok())
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|t| t.with_timezone(&Local));
        let date = when.map(|t| t.date_naive());
        if since.is_some_and(|start| date.is_none_or(|d| d < start)) {
            continue;
        }
        if let Some(date) = date {
            *data.days.entry(date).or_default() += 1;
        }
        if day.is_some() && day != date {
            continue;
        }
        if let Some(when) = when {
            data.hours[when.hour() as usize] += 1;
        }
        data.runs += 1;
        data.sessions.insert(s.session_id);
        if let Some(tokens) = s.tokens {
            data.tokens = Some(data.tokens.unwrap_or(0).saturating_add(tokens));
            let amount = data.models.entry(s.model.clone()).or_default();
            *amount = amount.saturating_add(tokens);
        }
        if let Some(cost) = s.cost_usd {
            data.cost = Some(data.cost.unwrap_or(0.) + cost);
        }
    }
    data
}
impl App {
    pub(super) fn usage_page(&self, width: Pixels, cx: &Context<Self>) -> Div {
        let today = Local::now().date_naive();
        let period = self.workspace.period;
        let since = period.and_then(|n| today.checked_sub_days(Days::new((n - 1).max(0) as u64)));
        let day = self.workspace.usage_day;
        let data = buckets(
            &self.workspace.usage,
            self.workspace.only_project,
            since,
            day,
        );
        let mut filters = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(self.project_filter(cx));
        for (i, (period, label)) in [(Some(7), "7 天"), (Some(30), "30 天"), (None, "全部时间")]
            .into_iter()
            .enumerate()
        {
            filters = filters.child(
                Button::new(("usage-period", i))
                    .focus_ring(false)
                    .small()
                    .ghost()
                    .selected(self.workspace.period == period)
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.workspace.period = period;
                        this.workspace.usage_day = None;
                        cx.notify()
                    })),
            );
        }
        if let Some(day) = day {
            filters = filters.child(
                Button::new("usage-clear-day")
                    .focus_ring(false)
                    .small()
                    .label(format!("{day} ×"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.usage_day = None;
                        cx.notify()
                    })),
            );
        }
        filters = filters.child(
            Button::new("usage-refresh")
                .focus_ring(false)
                .small()
                .ghost()
                .label("刷新")
                .on_click(cx.listener(|this, _, _, cx| this.refresh_page_data(cx))),
        );
        let mut stats = div().flex().gap(px(12.));
        if width < px(610.) {
            stats = stats.flex_wrap();
        }
        for (label, value) in [
            (
                "Token 用量",
                data.tokens.map(number).unwrap_or_else(|| "—".into()),
            ),
            (
                "已报告费用",
                data.cost
                    .map(|v| format!("${v:.2}"))
                    .unwrap_or_else(|| "—".into()),
            ),
            ("运行次数", number(data.runs as u64)),
            ("活跃会话", number(data.sessions.len() as u64)),
        ] {
            stats = stats.child(
                card(cx)
                    .flex_1()
                    .min_w(px(105.))
                    .child(subtle(label, cx))
                    .child(
                        div()
                            .mt_2()
                            .text_size(px(24.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(value),
                    ),
            );
        }
        let chart = hour_chart(&data.hours, cx);
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(filters)
            .child(stats)
            .child(self.activity_grid(width, today, since, &data.days, cx));
        if data.runs == 0 {
            return body.child(empty(
                "此范围暂无用量记录",
                "选择其他日期或项目可以查看已有数据。",
                cx,
            ));
        }
        let mut models: Vec<_> = data.models.into_iter().collect();
        models.sort_by_key(|(_, v)| std::cmp::Reverse(*v));
        let mut breakdown = card(cx)
            .flex_1()
            .min_w_0()
            .child(section_title("按模型用量", cx));
        for (model, n) in models {
            breakdown = breakdown.child(
                div()
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().min_w_0().truncate().child(model))
                    .child(subtle(number(n), cx)),
            );
        }
        let layout = div().flex().gap(px(12.));
        let layout = if width < px(760.) {
            layout.flex_col()
        } else {
            layout
        };
        body = body.child(layout.child(chart).child(breakdown));
        body
    }

    fn activity_grid(
        &self,
        width: Pixels,
        today: NaiveDate,
        since: Option<NaiveDate>,
        days: &BTreeMap<NaiveDate, usize>,
        cx: &Context<Self>,
    ) -> Div {
        use chrono::Datelike;
        let available_weeks = if width < px(580.) { 26 } else { 52 };
        let weeks = match since {
            Some(s) => (((today - s).num_days() as usize + 7) / 7 + 1).min(available_weeks),
            None => available_weeks,
        };
        let next_monday = today + Days::new(7 - today.weekday().num_days_from_monday() as u64);
        let start = next_monday - Days::new(weeks as u64 * 7);
        let max = days.values().copied().max().unwrap_or(1).max(1);
        let mut grid = div().flex().gap(px(2.)).mt_2();
        for w in 0..weeks {
            let mut week = div()
                .flex_1()
                .min_w_0()
                .max_w(px(14.))
                .flex()
                .flex_col()
                .gap(px(2.));
            for d in 0..7 {
                let date = start + Days::new((7 * w + d) as u64);
                let count = days.get(&date).copied().unwrap_or(0);
                if date > today || since.is_some_and(|s| date < s) {
                    week = week.child(div().h(px(10.)));
                    continue;
                }
                let color = if count == 0 {
                    cx.theme().secondary
                } else {
                    palette::tint(
                        cx.theme().success,
                        0.22 + 0.78 * (count as f32 / max as f32).sqrt(),
                    )
                };
                let label = format!("{date} · {count} 次运行");
                week = week.child(
                    Button::new(("usage-day", w * 7 + d))
                        .focus_ring(false)
                        .ghost()
                        .p_0()
                        .w_full()
                        .h(px(10.))
                        .rounded(px(2.))
                        .bg(color)
                        .when(self.workspace.usage_day == Some(date), |b| {
                            b.border_1().border_color(cx.theme().foreground)
                        })
                        .accessibility_label(label.clone())
                        .tooltip(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.workspace.usage_day =
                                (this.workspace.usage_day != Some(date)).then_some(date);
                            cx.notify()
                        })),
                );
            }
            grid = grid.child(week);
        }
        card(cx)
            .child(section_title("会话活动", cx))
            .child(grid)
            .child(
                div()
                    .mt_2()
                    .flex()
                    .justify_between()
                    .child(subtle(
                        since.unwrap_or(start).format("%Y-%m-%d").to_string(),
                        cx,
                    ))
                    .child(subtle("今天", cx)),
            )
    }
}
fn card(cx: &Context<App>) -> Div {
    div()
        .rounded(px(12.))
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().popover)
        .px(px(16.))
        .py(px(14.))
}
fn hour_chart(hours: &[usize; 24], cx: &Context<App>) -> Div {
    let max = hours.iter().copied().max().unwrap_or(0).max(1);
    let mut bars = div().h(px(110.)).mt_3().flex().items_end().gap(px(3.));
    for (hour, count) in hours.iter().copied().enumerate() {
        let hint = SharedString::from(format!("{hour:02}:00 · {count} 次运行"));
        let bar = div()
            .id(("usage-hour", hour))
            .flex_1()
            .min_w_0()
            .h(px(if count == 0 {
                1.
            } else {
                110. * count as f32 / max as f32
            }))
            .rounded_t_sm()
            .bg(if count == 0 {
                cx.theme().secondary
            } else {
                cx.theme().info
            })
            .tooltip(move |_, cx| cx.new(|_| Tooltip::new(hint.clone())).into());
        bars = bars.child(bar);
    }
    card(cx)
        .flex_1()
        .min_w_0()
        .child(section_title("各时段运行次数", cx))
        .child(bars)
        .child(
            div()
                .mt_1()
                .flex()
                .justify_between()
                .child(subtle("0 时", cx))
                .child(subtle("12 时", cx))
                .child(subtle("23 时", cx)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    #[::core::prelude::v1::test]
    fn filtering_a_day_preserves_the_activity_calendar_and_all_time_keeps_undated_runs() {
        let p = Uuid::new_v4();
        let chat = Uuid::new_v4();
        let date = NaiveDate::from_ymd_opt(2026, 10, 2).unwrap();
        let timestamp = |date: NaiveDate| {
            Local
                .from_local_datetime(&date.and_hms_opt(12, 0, 0).unwrap())
                .earliest()
                .unwrap()
                .timestamp_millis() as u64
        };
        let sample = |started_ms, tokens| UsageSample {
            run_id: Uuid::new_v4(),
            project_id: p,
            session_id: chat,
            model: "m".into(),
            started_ms,
            finished_ms: None,
            tokens,
            cost_usd: None,
        };
        let dates = [
            sample(Some(timestamp(date)), Some(10)),
            sample(Some(timestamp(date + Days::new(1))), Some(5)),
            sample(None, None),
        ];
        let all = buckets(&dates, None, None, None);
        assert_eq!(
            (all.runs, all.tokens, all.cost, all.hours[12]),
            (3, Some(15), None, 2)
        );
        let day = buckets(&dates, Some(p), Some(date), Some(date));
        assert_eq!(
            (day.runs, day.tokens, day.days.len(), day.sessions.len()),
            (1, Some(10), 2, 1)
        );
        assert_eq!(buckets(&dates, Some(Uuid::new_v4()), None, None).runs, 0);
    }
}
