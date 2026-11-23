//! The open context popover reads account windows independently of the chat's token report.
use super::*;
use chrono::{DateTime, Datelike, Local, TimeZone};
use fastvibe_app::presentation::{rate_limit_label, rate_limit_reached};
use fastvibe_core::harness::{limits::LimitReport, model::RateLimit};
use gpui_kit::component::FocusableExt;
use std::{cell::Cell, rc::Rc};

#[derive(PartialEq, Eq)]
struct Source {
    session: Option<Uuid>,
    harness: HarnessId,
    directory: Option<PathBuf>,
}

#[derive(Default)]
pub(in crate::ui) struct PlanUsage {
    source: Option<Source>,
    report: Option<(i64, LimitReport)>,
    request: Option<Task<()>>,
    failed: bool,
    pub(super) open: bool,
    pub(super) revision: u64,
    pub(super) context_anchor: Rc<Cell<context::ContextAnchor>>,
}

impl App {
    fn plan_source_matches(&self, source: &Source) -> bool {
        source.session == self.controller.snapshot.active_session
            && source.harness == self.picker_harness()
            && source.directory.as_deref() == self.working_directory()
    }

    pub(in crate::ui) fn sync_plan_selection(&mut self) {
        if self
            .plan_usage
            .source
            .as_ref()
            .is_some_and(|s| !self.plan_source_matches(s))
        {
            self.plan_usage = Default::default();
        }
    }

    pub(in crate::ui) fn plan_limits(&self, now: u64) -> Vec<&RateLimit> {
        let read = self
            .plan_usage
            .report
            .as_ref()
            .map(|(seq, report)| (*seq, report));
        self.controller
            .account_limits(self.picker_harness(), read, now)
    }

    pub(super) fn set_plan_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.sync_plan_selection();
        self.plan_usage.open = open;
        self.plan_usage.request = None;
        self.plan_usage.failed = false;
        self.plan_usage.revision += 1;
        cx.notify();
        if !open {
            return;
        }
        let harness = self.picker_harness();
        let directory = self.working_directory().map(Path::to_owned);
        self.plan_usage.source = Some(Source {
            session: self.controller.snapshot.active_session,
            harness,
            directory: directory.clone(),
        });
        let sequence = self
            .controller
            .view
            .as_ref()
            .map_or(0, |v| v.cursor.sequence);
        let Some(read) = self
            .controller
            .registry
            .get(harness)
            .and_then(|h| h.read_limits(directory))
        else {
            return;
        };
        self.plan_usage.request = Some(cx.spawn(async move |app, cx| {
            let result = read.recv().await;
            let _ = app.update(cx, |app, cx| {
                if !app
                    .plan_usage
                    .source
                    .as_ref()
                    .is_some_and(|source| app.plan_source_matches(source))
                {
                    return;
                }
                match result {
                    Ok(Ok(report)) => app.plan_usage.report = Some((sequence, report)),
                    _ => app.plan_usage.failed = true,
                }
                app.plan_usage.request = None;
                app.plan_usage.revision += 1;
                cx.notify();
            });
        }));
    }
}

fn reset_string<Tz: TimeZone>(at: DateTime<Tz>, now: &DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let left = at.naive_utc().signed_duration_since(now.naive_utc());
    if left.num_milliseconds() > 0 && left.num_hours() < 24 {
        let minutes = left.num_minutes().max(1);
        return match (minutes / 60, minutes % 60) {
            (0, m) => format!("{m} 分钟后重置"),
            (h, 0) => format!("{h} 小时后重置"),
            (h, m) => format!("{h} 小时 {m} 分钟后重置"),
        };
    }
    match (at.date_naive() - now.date_naive()).num_days() {
        0 => format!("{} 重置", at.format("%H:%M")),
        1..=6 => {
            let day = ["一", "二", "三", "四", "五", "六", "日"]
                [at.weekday().num_days_from_monday() as usize];
            format!("周{day} {} 重置", at.format("%H:%M"))
        }
        _ => format!("{}月{}日重置", at.month(), at.day()),
    }
}

pub(super) fn next_tick(limits: &[&RateLimit], now: u64) -> Option<u64> {
    limits
        .iter()
        .filter_map(|r| r.resets_at)
        .filter_map(|t| {
            let left = ((t * 1000.).ceil() as u64).checked_sub(now)?;
            // Above one day the caption is a local date. Below it, update when the displayed minute changes.
            Some(if left >= 86_400_000 {
                (left - 86_400_000 + 1).min(60_000)
            } else if left < 60_000 {
                left.max(1)
            } else {
                left % 60_000 + 1
            })
        })
        .min()
}

fn tier_label(raw: &str, harness: HarnessId) -> String {
    let name = raw
        .split(['_', '-', ' '])
        .filter(|s| !s.is_empty())
        .map(|word| {
            let mut letters = word.chars();
            letters
                .next()
                .map(|first| first.to_uppercase().collect::<String>() + letters.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ");
    match harness {
        HarnessId::Codex => format!("ChatGPT {name}"),
        HarnessId::ClaudeCode => format!("Claude {name}"),
        _ => name,
    }
}

pub(super) fn section(
    app: &App,
    limits: &[&RateLimit],
    now: u64,
    owner: WeakEntity<App>,
    cx: &gpui_kit::App,
) -> Option<Div> {
    let state = &app.plan_usage;
    let tier = state
        .report
        .as_ref()
        .and_then(|(_, r)| r.plan.as_deref())
        .map(|s| tier_label(s, app.picker_harness()));
    if limits.is_empty() && tier.is_none() && state.request.is_none() && !state.failed {
        return None;
    }
    let muted = cx.theme().muted_foreground;
    let mut section = div()
        .border_t(px(0.5))
        .border_color(cx.theme().border)
        .px(px(14.))
        .pt(px(10.))
        .pb(px(12.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .font_weight(FontWeight::MEDIUM)
                .child("使用额度")
                .when_some(tier, |row, tier| {
                    row.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .px(px(6.))
                            .rounded(crate::ui::tokens::RADIUS_SM)
                            .line_height(px(20.))
                            .bg(cx.theme().secondary)
                            .text_size(px(11.))
                            .child(tier),
                    )
                }),
        );
    let local_now = DateTime::from_timestamp_millis(now as i64).map(|t| t.with_timezone(&Local));
    for r in limits {
        let label = rate_limit_label(r);
        let used = r.used_percent.map(|n| n.clamp(0., 100.));
        let share = used.unwrap_or(0.) / 100.;
        let ink = context::context_color(if rate_limit_reached(r) { 1. } else { share }, cx);
        let at = r
            .resets_at
            .and_then(|t| DateTime::from_timestamp_millis((t * 1000.) as i64))
            .map(|t| t.with_timezone(&Local));
        let value = used
            .map(|v| format!("{:.0}%", v.round()))
            .unwrap_or_else(|| "—".into());
        section = section.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                        .when_some(at.zip(local_now), |row, (at, now)| {
                            let tip = format!("{} 重置", at.format("%Y-%m-%d %H:%M:%S %:z"));
                            row.child(
                                div()
                                    .id(SharedString::from(format!("plan-reset-{}", r.id)))
                                    .flex_shrink_0()
                                    .text_size(px(12.))
                                    .text_color(muted)
                                    .child(reset_string(at, &now))
                                    .tooltip(move |_, cx| {
                                        cx.new(|_| Tooltip::new(tip.clone())).into()
                                    }),
                            )
                        })
                        .child(
                            div()
                                .min_w(px(36.))
                                .flex_shrink_0()
                                .text_right()
                                .child(value),
                        ),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("plan-limit-{}", r.id)))
                        .role(accesskit::Role::Meter)
                        .aria_label(format!("{label}已用额度"))
                        .aria_min_numeric_value(0.)
                        .aria_max_numeric_value(100.)
                        .when_some(used, |bar, v| bar.aria_numeric_value(v.round()))
                        .h(px(4.))
                        .overflow_hidden()
                        .rounded(px(2.))
                        .bg(cx.theme().secondary)
                        .child(
                            div()
                                .h_full()
                                .rounded(px(2.))
                                .w(relative(share as f32))
                                .bg(ink),
                        ),
                ),
        );
    }
    if state.failed {
        let message = if limits.is_empty() {
            "无法读取账户额度"
        } else {
            "更新失败，显示上次额度"
        };
        section = section.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().text_color(muted).child(message))
                .child(
                    Button::new("retry-plan-usage")
                        .focus_ring(false)
                        .ghost()
                        .xsmall()
                        .label("重试")
                        .on_click(move |_, _, cx| {
                            let _ = owner.update(cx, |app, cx| app.set_plan_open(true, cx));
                        }),
                ),
        );
    } else if limits.is_empty() && state.request.is_some() {
        section = section.child(div().text_color(muted).child("正在读取账户额度…"));
    }
    Some(section)
}

#[cfg(test)]
mod tests {
    use super::{DateTime, reset_string};
    #[test]
    fn reset_captions_use_elapsed_minutes_then_local_calendar_days() {
        let now = DateTime::parse_from_rfc3339("2026-11-19T22:30:00+08:00").unwrap();
        for (minutes, expected) in [
            (0, "22:30 重置"),
            (1, "1 分钟后重置"),
            (61, "1 小时 1 分钟后重置"),
            (180, "3 小时后重置"),
            (1440, "周五 22:30 重置"),
            (6 * 1440, "周三 22:30 重置"),
            (7 * 1440, "11月26日重置"),
        ] {
            assert_eq!(
                reset_string(now + chrono::Duration::minutes(minutes), &now),
                expected
            );
        }
    }
}
