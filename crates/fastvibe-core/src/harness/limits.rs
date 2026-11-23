//! Account quotas reported by a driver. A window is distinct from a chat's context capacity.
use super::{model::RateLimit, *};
use std::{collections::HashSet, time::Duration};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LimitReport {
    pub plan: Option<String>,
    pub windows: Vec<RateLimit>,
}

pub type LimitRead = async_channel::Receiver<Result<LimitReport, String>>;

pub(super) fn read(driver: HarnessId, exe: String, cwd: Option<PathBuf>) -> LimitRead {
    metadata::read(
        driver,
        exe,
        cwd,
        Duration::from_secs(15),
        "读取账户额度超时",
        async move |rpc| {
            if driver == HarnessId::Codex {
                rpc.init().await?;
                return codex_report(&rpc.call("account/rateLimits/read", json!({})).await?);
            }
            rpc.claude_control(commands::claude_initialize()).await?;
            let data = rpc
                .claude_control(
                    json!({"type":"control_request","request_id":"fastvibe-plan-usage",
            "request":{"subtype":"get_usage","skip_behaviors":true}}),
                )
                .await?;
            claude_report(&data)
        },
    )
}

fn name(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}

pub(crate) fn codex_windows(snapshot: &Value, map_key: Option<&str>) -> Vec<RateLimit> {
    let pool = name(&snapshot["limitId"])
        .or(map_key)
        .filter(|&id| id != "codex");
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|slot| {
            let v = &snapshot[slot];
            v.is_object().then(|| RateLimit {
                // Keep the original default-pool keys so older and newer runs agree.
                id: pool.map_or_else(|| slot.into(), |p| format!("{p}/{slot}")),
                pool: pool.map(|id| name(&snapshot["limitName"]).unwrap_or(id).to_owned()),
                label: None,
                used_percent: v["usedPercent"].as_f64().map(|n| n.clamp(0., 100.)),
                resets_at: v["resetsAt"].as_f64(),
                window_minutes: v["windowDurationMins"].as_u64(),
                status: None,
            })
        })
        .collect()
}

fn codex_report(data: &Value) -> Result<LimitReport> {
    let default = &data["rateLimits"];
    let mut plan = name(&default["planType"]);
    let mut windows = Vec::new();
    if let Some(map) = data["rateLimitsByLimitId"].as_object() {
        for (key, snapshot) in map {
            plan = plan.or_else(|| name(&snapshot["planType"]));
            windows.extend(codex_windows(snapshot, Some(key)));
        }
    } else {
        anyhow::ensure!(default.is_object(), "额度报告缺少额度窗口");
        windows = codex_windows(default, None);
    }
    Ok(LimitReport {
        plan: plan.filter(|&p| p != "unknown").map(str::to_owned),
        windows,
    })
}

fn claude_report(data: &Value) -> Result<LimitReport> {
    let available = data["rate_limits_available"]
        .as_bool()
        .context("当前助手未提供账户额度报告")?;
    let limits = &data["rate_limits"];
    let mut report = LimitReport {
        plan: name(&data["subscription_type"]).map(str::to_owned),
        ..Default::default()
    };
    if !available {
        return Ok(report);
    }
    anyhow::ensure!(limits.is_object(), "额度报告缺少额度窗口");
    let mut seen = HashSet::new();
    let mut add = |id: String, label: Option<String>, v: &Value| {
        // The usage query returns a percentage. Live rate_limit_event records return a fraction.
        let used = v["utilization"].as_f64().map(|n| n.clamp(0., 100.));
        let resets = name(&v["resets_at"])
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|t| t.timestamp_millis() as f64 / 1000.);
        if (used.is_some() || resets.is_some()) && seen.insert(id.clone()) {
            report.windows.push(RateLimit {
                id,
                label,
                pool: None,
                used_percent: used,
                resets_at: resets,
                window_minutes: None,
                status: None,
            });
        }
    };
    for id in ["five_hour", "seven_day"] {
        add(id.into(), None, &limits[id]);
    }
    for v in limits["model_scoped"].as_array().into_iter().flatten() {
        if let Some(model) = name(&v["display_name"]) {
            let slug = model
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join("_")
                .to_ascii_lowercase();
            if !slug.is_empty() {
                add(
                    format!("seven_day_{slug}"),
                    Some(format!("{model} · 7 天")),
                    v,
                );
            }
        }
    }
    for id in ["seven_day_opus", "seven_day_sonnet"] {
        add(id.into(), None, &limits[id]);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_reads_distinct_pools_with_or_without_the_multi_pool_field() {
        let default = json!({"primary":{"usedPercent":40,"resetsAt":987,"windowDurationMins":300},"planType":"pro"});
        let special = json!({"limitName":"Code Review","primary":{"usedPercent":40,"resetsAt":987,"windowDurationMins":300},"secondary":{"usedPercent":102}});
        let report = codex_report(&json!({"rateLimits":default, "rateLimitsByLimitId":{"review":special,"codex":default}})).unwrap();
        assert_eq!(report.plan.as_deref(), Some("pro"));
        assert_eq!(report.windows.len(), 3);
        let get = |id| report.windows.iter().find(|w| w.id == id).unwrap();
        assert_eq!(
            get("review/primary").used_percent,
            get("primary").used_percent
        );
        assert_eq!(get("review/primary").pool.as_deref(), Some("Code Review"));
        assert_eq!(get("review/secondary").used_percent, Some(100.));
        assert_eq!(
            codex_report(&json!({"rateLimits":default}))
                .unwrap()
                .windows,
            [get("primary").clone()]
        );
        assert!(codex_report(&json!({})).is_err());
    }

    #[test]
    fn claude_query_percentages_and_offset_timestamps_match_live_windows() {
        let wire = json!({"rate_limits_available": true,"rate_limits":{
            "five_hour":{"utilization":0.5,"resets_at":"1970-01-01T08:01:00.321+08:00"},
            "seven_day":null, "model_scoped":[{"display_name":"Sonnet","utilization":20.5},{"display_name":"Fable 5","utilization":100}],
            "seven_day_sonnet":{"utilization":49}}});
        let report = claude_report(&wire).unwrap();
        assert_eq!(
            report
                .windows
                .iter()
                .map(|w| w.id.as_str())
                .collect::<Vec<_>>(),
            ["five_hour", "seven_day_sonnet", "seven_day_fable_5"]
        );
        assert_eq!(report.windows[0].resets_at, Some(60.321));
        let live =
            ClaudeParser::default().parse(&json!({"type":"rate_limit_event","rate_limit_info":{
                "rateLimitType":"five_hour","utilization":0.005,"resetsAt":60.321
            }}));
        assert!(live.iter().any(|e| matches!(e, AgentEvent::Normalized(e) if matches!(&e.change,model::Change::RateLimits(w) if w == &report.windows[..1]))));
        assert_eq!(report.windows[1].used_percent, Some(20.5));
        assert_eq!(
            claude_report(&json!({"rate_limits_available":false})).unwrap(),
            LimitReport::default()
        );
        assert!(claude_report(&json!({})).is_err());
        assert!(claude_report(&json!({"rate_limits_available":true})).is_err());
    }
}
