use fastvibe_core::{
    Session,
    harness::{RunState, ending::TurnEndReason},
    repository::{RunView, SessionView},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Done,
    Interrupted,
    Failed,
    Reported(TurnEndReason),
}

pub fn ending(run: &RunView) -> Option<Ending> {
    let reason = run.view.end_reason();
    match run.view.state? {
        RunState::Stopped => Some(Ending::Reported(TurnEndReason::Cancelled)),
        RunState::Interrupted => Some(Ending::Interrupted),
        RunState::Failed => Some(if let Some(reason) = reason {
            Ending::Reported(reason)
        } else if run
            .view
            .error
            .as_deref()
            .is_some_and(TurnEndReason::credit_error)
        {
            Ending::Reported(TurnEndReason::OutOfCredit)
        } else {
            Ending::Failed
        }),
        RunState::Completed => Some(reason.map_or(Ending::Done, Ending::Reported)),
        _ => None,
    }
}

pub fn reason_label(reason: TurnEndReason) -> &'static str {
    match reason {
        TurnEndReason::Cancelled => "已取消",
        TurnEndReason::OutputLimit => "已达到输出长度上限",
        TurnEndReason::RequestLimit => "已达到请求次数上限",
        TurnEndReason::BudgetLimit => "已达到本轮费用上限",
        TurnEndReason::ContextLimit => "已达到上下文容量上限",
        TurnEndReason::Refusal => "模型拒绝了请求",
        TurnEndReason::OutOfCredit => "模型服务商余额不足",
    }
}

pub fn credit_retry<'a>(session: &Session, view: &'a SessionView) -> Option<&'a RunView> {
    let run = view.runs.last()?;
    (session.id == view.cursor.session_id
        && !session.archived
        && session.routine_id.is_none()
        && !session.state.is_active()
        && run.harness == session.harness
        && run.view.state == Some(RunState::Failed)
        && run.requested_model == session.model
        && ending(run) == Some(Ending::Reported(TurnEndReason::OutOfCredit)))
    .then_some(run)
}

impl Ending {
    pub fn is_stop_tag(self) -> bool {
        matches!(self, Self::Reported(reason) if reason != TurnEndReason::OutOfCredit)
    }

    pub fn caption(self, run: &RunView) -> String {
        let millis = run
            .started_ms
            .zip(run.finished_ms)
            .and_then(|(a, b)| b.checked_sub(a));
        let duration = |ms: u64| {
            let seconds = ms.saturating_add(500) / 1000;
            match seconds {
                0..60 => format!("{seconds} 秒"),
                60..3600 => format!("{} 分 {} 秒", seconds / 60, seconds % 60),
                _ => format!("{} 小时 {} 分", seconds / 3600, seconds % 3600 / 60),
            }
        };
        let label = match self {
            Self::Done => {
                return millis
                    .map_or_else(|| "已完成".into(), |ms| format!("用时 {}", duration(ms)));
            }
            Self::Interrupted => "运行已中断",
            Self::Failed => "本轮对话失败",
            Self::Reported(reason) => reason_label(reason),
        };
        millis
            .filter(|&ms| ms >= 1000)
            .map_or_else(|| label.into(), |ms| format!("{label} · {}", duration(ms)))
    }
}
