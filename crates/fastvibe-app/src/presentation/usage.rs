//! Window usage and quota projections shared by the composer and conversation.
use super::*;
use fastvibe_core::HarnessId;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContextUsage {
    pub used: Option<u64>,
    pub window: Option<u64>,
}

impl ContextUsage {
    pub fn share(self) -> Option<f64> {
        Some(self.used? as f64 / self.window.filter(|cap| *cap > 0)? as f64)
    }

    pub fn percent(self) -> Option<u8> {
        Some((self.share()? * 100.).round().clamp(0., 100.) as u8)
    }
}

/// Use one request from the main agent. Turn, model and session totals may
/// include many requests, so they cannot measure the occupied context.
pub fn context_usage(view: &SessionView) -> Option<ContextUsage> {
    view.runs
        .iter()
        .rev()
        .find_map(run_context)
        .map(|r| r.usage)
}

#[derive(Clone, Copy, Default)]
pub struct ContextReading<'a> {
    pub usage: ContextUsage,
    pub model: Option<&'a str>,
}

pub fn composer_context(
    view: &SessionView,
    harness: fastvibe_core::HarnessId,
) -> Option<ContextReading<'_>> {
    bound_context(view, harness, None)
}

pub(crate) fn bound_context<'a>(
    view: &'a SessionView,
    harness: HarnessId,
    binding: Option<&str>,
) -> Option<ContextReading<'a>> {
    let (latest, prior) = view.runs.split_last()?;
    if latest.harness != harness {
        return None;
    }
    let mut same_context = prior
        .iter()
        .rev()
        .take_while(|r| same_context(latest, r, binding));
    let mut reading = run_context(latest).or_else(|| same_context.find_map(run_context))?;
    if reading.usage.window.is_none() && reading.model.is_some() {
        reading.usage.window = same_context
            .filter_map(run_context)
            .take_while(|r| r.model == reading.model)
            .find_map(|r| r.usage.window);
    }
    Some(reading)
}

fn same_context(latest: &RunView, previous: &RunView, binding: Option<&str>) -> bool {
    // Before the first frame of a resumed turn, its saved binding identifies
    // the context. A new directory or connection cannot inherit an earlier reading.
    let remote = latest.view.remote_session_id.as_deref().or(binding);
    let model = latest.view.model.as_deref();
    previous.harness == latest.harness
        && remote.is_some()
        && remote == previous.view.remote_session_id.as_deref()
        && latest
            .directory
            .as_ref()
            .zip(previous.directory.as_ref())
            .is_none_or(|(a, b)| a == b)
        && (latest.requested_model.is_empty()
            || previous.requested_model.is_empty()
            || latest.requested_model == previous.requested_model)
        && model
            .zip(previous.view.model.as_deref())
            .is_none_or(|(a, b)| a == b)
}

/// Occupied context added since the turn started. The total billed across calls
/// includes old input on each request and cannot measure this difference.
pub fn turn_token_count(view: &SessionView, run: Uuid) -> Option<u64> {
    let index = view.runs.iter().position(|r| r.run_id == run)?;
    let current = &view.runs[index];
    let after = run_context(current)?;
    let before = view.runs[..index]
        .iter()
        .rev()
        .take_while(|r| same_context(current, r, None))
        .filter_map(run_context)
        .find(|r| r.usage.used.is_some())?;
    if after.model.zip(before.model).is_some_and(|(a, b)| a != b) {
        return None;
    }
    after
        .usage
        .used?
        .checked_sub(before.usage.used?)
        .filter(|n| *n > 0)
}

fn run_context(run: &fastvibe_core::repository::RunView) -> Option<ContextReading<'_>> {
    let usage = || reply::root_usage(run);
    let request =
        usage().find(|u| matches!(u.value.scope, UsageScope::LastRequest | UsageScope::Message));
    let used = request.and_then(|u| {
        let t = &u.value.tokens;
        t.total.or_else(|| {
            // Codex input includes cached input and output includes reasoning.
            let mut input = t.input?;
            if run.harness == HarnessId::ClaudeCode && u.value.scope == UsageScope::Message {
                input = input
                    .saturating_add(t.cache_read.unwrap_or(0))
                    .saturating_add(t.cache_write.unwrap_or(0));
            }
            Some(input.saturating_add(t.output.unwrap_or(0)))
        })
    });
    let model = request
        .and_then(|u| u.value.model.as_ref())
        .or(run.view.model.as_ref());
    let reported_window = |u: &Scoped<UsageView>| u.value.context_window.filter(|n| *n > 0);
    let window = request.and_then(reported_window).or_else(|| {
        usage()
            .filter(|u| request.is_none_or(|req| u.scope.same_owner(&req.scope)))
            .filter(|u| match u.value.scope {
                UsageScope::Session => u.value.model.is_none() || u.value.model.as_ref() == model,
                UsageScope::Model => model.is_some() && u.value.model.as_ref() == model,
                _ => false,
            })
            .find_map(reported_window)
    });
    (used.is_some() || window.is_some()).then_some(ContextReading {
        usage: ContextUsage { used, window },
        model: model.map(String::as_str),
    })
}

pub fn context_usage_percent(view: &SessionView) -> Option<u8> {
    context_usage(view)?.percent()
}

pub fn reported_limits(view: &SessionView, harness: HarnessId, now: u64) -> Vec<&RateLimit> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for run in view.runs.iter().rev().filter(|r| r.harness == harness) {
        for limit in &run.view.rate_limits {
            let r = &limit.value;
            if limit.scope.is_root(run.view.remote_session_id.as_deref())
                && seen.insert(&r.id)
                && r.resets_at.is_none_or(|t| t > now as f64 / 1000.)
            {
                result.push(r);
            }
        }
    }
    result
}

pub fn rate_limit_label(r: &RateLimit) -> String {
    if let Some(name) = r.label.as_ref().filter(|s| !s.trim().is_empty()) {
        return name.clone();
    }
    let window = match r.window_minutes {
        Some(n) if n > 0 && n % 1440 == 0 => format!("{} 天", n / 1440),
        Some(n) if n > 0 && n % 60 == 0 => format!("{} 小时", n / 60),
        Some(n) => format!("{n} 分钟"),
        None => match r.id.as_str() {
            "five_hour" => "5 小时",
            "seven_day" => "7 天",
            "seven_day_opus" => "Opus · 7 天",
            "seven_day_sonnet" => "Sonnet · 7 天",
            "monthly" => "每月",
            "annual" => "每年",
            "primary" => "主要额度",
            "secondary" => "次要额度",
            id if id.starts_with("seven_day_") => {
                let family = id.trim_start_matches("seven_day_").replace('_', " ");
                return format!("{family} · 7 天");
            }
            _ if r.id.ends_with("/primary") => "主要额度",
            _ if r.id.ends_with("/secondary") => "次要额度",
            _ => "当前额度",
        }
        .to_owned(),
    };
    match &r.pool {
        Some(pool) => format!("{window} · {pool}"),
        None => window,
    }
}

pub fn rate_limit_reached(r: &RateLimit) -> bool {
    matches!(r.status.as_deref(), Some("rejected" | "reached"))
        || r.used_percent.is_some_and(|v| v >= 100.)
}

pub fn warning_limit<'a>(limits: &[&'a RateLimit], model: Option<&str>) -> Option<&'a RateLimit> {
    fullest(limits.iter().copied().filter(|r| match r.id.as_str() {
        "seven_day_opus" => model.is_none_or(|m| m.to_ascii_lowercase().contains("opus")),
        "seven_day_sonnet" => model.is_none_or(|m| m.to_ascii_lowercase().contains("sonnet")),
        _ => true,
    }))
    .filter(|r| is_warning(r))
}

fn is_warning(r: &RateLimit) -> bool {
    rate_limit_reached(r) || r.used_percent.is_some_and(|n| n.round() >= 70.)
}

pub fn warning_limit_for_model<'a>(
    limits: &[&'a RateLimit],
    model: Option<&str>,
    catalog: &[fastvibe_core::harness::ModelSpec],
) -> Option<&'a RateLimit> {
    fullest_limit_for_model(limits, model, catalog).filter(|r| is_warning(r))
}

pub fn fullest_limit_for_model<'a>(
    limits: &[&'a RateLimit],
    model: Option<&str>,
    catalog: &[fastvibe_core::harness::ModelSpec],
) -> Option<&'a RateLimit> {
    let selected = model.and_then(|id| catalog.iter().find(|m| id == m.id || id == m.label));
    let Some(selected) = selected else {
        return fullest(limits.iter().copied());
    };
    fn words(text: &str) -> impl Iterator<Item = String> {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
    }
    let family_windows = limits.iter().any(|r| r.id.starts_with("seven_day_"));
    if !family_windows {
        return fullest(limits.iter().copied());
    }
    let known: HashSet<_> = catalog
        .iter()
        .flat_map(|m| words(&m.id).chain(words(&m.label)))
        .collect();
    let own: HashSet<_> = words(&selected.id)
        .chain(words(&selected.label))
        .chain(words(&selected.description))
        .collect();
    fullest(limits.iter().copied().filter(|r| {
        r.id.strip_prefix("seven_day_").is_none_or(|family| {
            !family.split('_').all(|name| known.contains(name))
                || family.split('_').all(|name| own.contains(name))
        })
    }))
}

fn fullest<'a>(limits: impl Iterator<Item = &'a RateLimit>) -> Option<&'a RateLimit> {
    limits.max_by(|a, b| {
        rate_limit_reached(a)
            .cmp(&rate_limit_reached(b))
            .then_with(|| {
                a.used_percent
                    .unwrap_or(f64::NEG_INFINITY)
                    .total_cmp(&b.used_percent.unwrap_or(f64::NEG_INFINITY))
            })
    })
}

#[cfg(test)]
mod tests {
    use super::{ContextUsage, reported_limits, warning_limit};
    use fastvibe_core::harness::{
        HarnessId,
        model::{RateLimit, Scope, Scoped, ViewState},
    };
    use fastvibe_core::repository::{RunView, SessionView, ViewCursor};
    use uuid::Uuid;

    fn run(harness: HarnessId, reports: &[(&str, f64, f64)]) -> RunView {
        let rate_limits = reports
            .iter()
            .map(|(id, used, reset)| Scoped {
                scope: Default::default(),
                value: RateLimit {
                    pool: None,
                    id: id.to_string(),
                    used_percent: Some(*used),
                    resets_at: Some(*reset),
                    label: None,
                    window_minutes: None,
                    status: None,
                },
            })
            .collect();
        RunView {
            directory: None,
            requested_model: "default".into(),
            run_id: Uuid::new_v4(),
            harness,
            view: ViewState {
                rate_limits,
                ..Default::default()
            },
            started_ms: None,
            assistant_ms: None,
            finished_ms: None,
        }
    }

    #[test]
    fn local_command_usage_keeps_the_last_model_reading_in_the_composer_and_session_total() {
        use fastvibe_core::{AgentEvent, harness::ClaudeParser};
        use serde_json::json;
        let mut run = run(HarnessId::ClaudeCode, &[]);
        let mut parser = ClaudeParser::default();
        for (model, id, input, output) in
            [("real", "reply", 100, 20), ("<synthetic>", "local", 0, 0)]
        {
            let events = parser.parse(&json!({"type":"assistant","session_id":"root","message":{
                "id":id,"model":model,"content":[{"type":"text","text":"output"}],
                "usage":{"input_tokens":input,"output_tokens":output}
            }}));
            for event in events {
                if let AgentEvent::Normalized(e) = event {
                    run.view.apply(&e);
                }
            }
        }
        let view = SessionView {
            cursor: ViewCursor {
                session_id: Uuid::new_v4(),
                sequence: 0,
            },
            runs: vec![run],
        };
        let reading = super::composer_context(&view, HarnessId::ClaudeCode).unwrap();
        assert_eq!(reading.model, Some("real"));
        assert_eq!(reading.usage.used, Some(120));
        assert_eq!(view.reported_usage().tokens.total, Some(120));
    }

    #[test]
    fn waiting_for_a_request_retains_only_the_bound_directory_and_selected_model() {
        use fastvibe_core::harness::model::{TokenUsage, UsageScope, UsageView};
        let mut previous = run(HarnessId::Codex, &[]);
        previous.directory = Some("/old".into());
        previous.view.remote_session_id = Some("bound".into());
        previous.view.usage.push(Scoped {
            scope: Scope::default(),
            value: UsageView {
                id: "last".into(),
                scope: UsageScope::LastRequest,
                model: None,
                tokens: TokenUsage {
                    total: Some(25),
                    ..Default::default()
                },
                cost_usd: None,
                context_window: Some(100),
                max_output_tokens: None,
                duration_ms: None,
            },
        });
        let mut next = run(HarnessId::Codex, &[]);
        next.directory = previous.directory.clone();
        let mut chat = SessionView {
            cursor: ViewCursor {
                session_id: Uuid::new_v4(),
                sequence: 2,
            },
            runs: vec![previous, next],
        };
        let read = |chat: &SessionView, binding| {
            super::bound_context(chat, HarnessId::Codex, binding).and_then(|r| r.usage.percent())
        };
        assert_eq!(read(&chat, None), None);
        assert_eq!(read(&chat, Some("bound")), Some(25));
        chat.runs[1].requested_model = "new-model".into();
        assert_eq!(read(&chat, Some("bound")), None);
        chat.runs[1].requested_model = chat.runs[0].requested_model.clone();
        chat.runs[1].directory = Some("/new".into());
        assert_eq!(read(&chat, Some("bound")), None);
    }

    #[test]
    fn a_resumed_request_uses_only_the_window_of_its_own_model_and_connection() {
        use fastvibe_core::harness::model::{TokenUsage, UsageScope, UsageView};
        let mut first = run(HarnessId::Codex, &[]);
        first.view.model = Some("one".into());
        first.view.remote_session_id = Some("thread".into());
        first.view.usage.push(Scoped {
            scope: Scope::default(),
            value: UsageView {
                id: "req".into(),
                model: Some("one".into()),
                scope: UsageScope::LastRequest,
                tokens: TokenUsage {
                    total: Some(1200),
                    ..Default::default()
                },
                cost_usd: None,
                context_window: Some(10000),
                max_output_tokens: None,
                duration_ms: None,
            },
        });
        let mut second = first.clone();
        second.run_id = Uuid::new_v4();
        second.view.usage[0].value.context_window = None;
        second.view.usage[0].value.tokens.total = Some(3300);
        let mut view = SessionView {
            cursor: ViewCursor {
                session_id: Uuid::new_v4(),
                sequence: 2,
            },
            runs: vec![first, second],
        };
        let reading = super::composer_context(&view, HarnessId::Codex)
            .unwrap()
            .usage;
        assert_eq!(
            reading,
            ContextUsage {
                used: Some(3300),
                window: Some(10000)
            }
        );
        view.runs[1].view.remote_session_id = Some("another".into());
        assert_eq!(
            super::composer_context(&view, HarnessId::Codex)
                .unwrap()
                .usage
                .window,
            None
        );
        view.runs[1].view.remote_session_id = Some("thread".into());
        view.runs[1].view.model = Some("other-model".into());
        assert_eq!(
            super::composer_context(&view, HarnessId::Codex)
                .unwrap()
                .usage
                .window,
            None
        );
        view.runs.push(run(HarnessId::ClaudeCode, &[]));
        assert!(super::composer_context(&view, HarnessId::Codex).is_none());
    }

    #[test]
    fn live_turn_growth_uses_the_same_request_meter_in_both_harnesses() {
        use fastvibe_core::{
            AgentEvent,
            harness::{ClaudeParser, CodexParser},
        };
        use serde_json::json;
        for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
            let read = |used, cumulative| {
                let mut r = run(harness, &[]);
                r.view.remote_session_id = Some("session".into());
                r.directory = Some("/project".into());
                let frames = if harness == HarnessId::Codex {
                    CodexParser::default().parse(
                        &json!({"method":"thread/tokenUsage/updated","params":{
                        "threadId":"session","turnId":"turn","tokenUsage":{
                            "last":{"totalTokens":used},"total":{"totalTokens":cumulative}}}}),
                    )
                } else {
                    let mut parser = ClaudeParser::default();
                    let mut frames = parser.parse(&json!({"type":"assistant","session_id":"session","message":{
                        "id":"reply","model":"model","content":[{"type":"text","text":"Hi"}],
                        "usage":{"input_tokens":used - 5,"cache_read_input_tokens":3,"output_tokens":2}}}));
                    frames.extend(parser.parse(
                        &json!({"type":"result","session_id":"session","subtype":"success",
                        "usage":{"input_tokens":cumulative,"output_tokens":2}}),
                    ));
                    frames
                };
                for event in frames {
                    if let AgentEvent::Normalized(e) = event {
                        r.view.apply(&e);
                    }
                }
                r
            };
            let mut chat = SessionView {
                cursor: ViewCursor {
                    session_id: Uuid::new_v4(),
                    sequence: 0,
                },
                runs: vec![read(100, 14000), read(120, 17000)],
            };
            let id = chat.runs[1].run_id;
            assert_eq!(super::turn_token_count(&chat, chat.runs[0].run_id), None);
            assert_eq!(super::turn_token_count(&chat, id), Some(20), "{harness:?}");
            chat.runs[0] = read(135, 14000);
            assert_eq!(super::turn_token_count(&chat, id), None, "compacted");
            chat.runs[0] = read(90, 14000);
            chat.runs[0].directory = Some("/elsewhere".into());
            assert_eq!(
                super::turn_token_count(&chat, id),
                None,
                "changed directory"
            );
            chat.runs[0] = read(90, 14000);
            chat.runs[0].view.remote_session_id = Some("other".into());
            assert_eq!(
                super::turn_token_count(&chat, id),
                None,
                "changed connection"
            );
        }
    }

    #[test]
    fn weekly_model_limits_apply_to_catalog_families_and_unknown_selections() {
        use super::warning_limit_for_model;
        use fastvibe_core::harness::ModelSpec;
        let catalog: Vec<_> = ["Fast Model", "Fable 5"]
            .into_iter()
            .map(|label| ModelSpec {
                id: label.to_lowercase().replace(' ', "-"),
                label: label.into(),
                ..Default::default()
            })
            .collect();
        let run = run(
            HarnessId::ClaudeCode,
            &[
                ("seven_day_fable_5", 99., 100.),
                ("seven_day_unlisted", 74., 100.),
            ],
        );
        let limits: Vec<_> = run.view.rate_limits.iter().map(|r| &r.value).collect();
        for (model, expected) in [
            (Some("fast-model"), "seven_day_unlisted"),
            (Some("fable-5"), "seven_day_fable_5"),
            (None, "seven_day_fable_5"),
            (Some("undiscovered"), "seven_day_fable_5"),
        ] {
            assert_eq!(
                warning_limit_for_model(&limits, model, &catalog)
                    .unwrap()
                    .id,
                expected
            );
        }
    }

    #[test]
    fn quota_uses_the_latest_root_report_and_expires_at_the_reset_time() {
        let mut latest = run(
            HarnessId::Codex,
            &[("primary", 100., 500.), ("secondary", 76., 600.)],
        );
        let mut child = latest.view.rate_limits[0].clone();
        child.scope = Scope {
            agent_id: Some("worker".into()),
            ..Default::default()
        };
        child.value.id = "child".into();
        latest.view.rate_limits.push(child);
        let view = SessionView {
            cursor: ViewCursor {
                session_id: Uuid::new_v4(),
                sequence: 1,
            },
            runs: vec![
                run(HarnessId::Codex, &[("primary", 98., 900.)]),
                latest,
                run(
                    HarnessId::ClaudeCode,
                    &[("seven_day_opus", 98., 800.), ("five_hour", 71., 800.)],
                ),
            ],
        };
        let codex = reported_limits(&view, HarnessId::Codex, 500_000);
        assert_eq!(codex.len(), 1);
        assert_eq!(warning_limit(&codex, None).unwrap().id, "secondary");
        let claude = reported_limits(&view, HarnessId::ClaudeCode, 500_000);
        assert_eq!(
            warning_limit(&claude, Some("claude-sonnet-4-6"))
                .unwrap()
                .id,
            "five_hour"
        );
        assert_eq!(
            warning_limit(&claude, Some("claude-opus-4-8")).unwrap().id,
            "seven_day_opus"
        );
        assert!(reported_limits(&view, HarnessId::ClaudeCode, 800_000).is_empty());
    }

    #[test]
    fn context_distinguishes_missing_capacity_empty_window_and_overflow() {
        for cap in [None, Some(0)] {
            assert_eq!(
                ContextUsage {
                    used: Some(1),
                    window: cap
                }
                .share(),
                None
            );
        }
        assert_eq!(
            ContextUsage {
                used: None,
                window: Some(100)
            }
            .share(),
            None
        );
        assert_eq!(
            ContextUsage {
                used: Some(0),
                window: Some(100)
            }
            .share(),
            Some(0.)
        );
        assert_eq!(
            ContextUsage {
                used: Some(110),
                window: Some(100)
            }
            .share(),
            Some(1.1)
        );
    }
}
