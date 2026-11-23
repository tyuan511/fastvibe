//! Session marks follow cache phases. A sidebar shares one wake-up across visible
//! rows; only an open preview also follows its remaining whole minutes.
use super::*;
use fastvibe_core::{
    Session,
    harness::cache::{CacheExpiry, CachePhase, MINUTE, PromptCache},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowCache {
    Hidden,
    NoRequest,
    Timed(CacheExpiry),
}

impl RowCache {
    pub(super) fn for_session(s: &Session, status: SessionStatus) -> Self {
        Self::from_request(
            s.prompt_cache(),
            s.state.is_active()
                || matches!(
                    status,
                    SessionStatus::WaitingForYou | SessionStatus::Running
                ),
        )
    }

    fn from_request(request: Option<PromptCache>, busy: bool) -> Self {
        if busy {
            return Self::Hidden;
        }
        match request {
            None => Self::NoRequest,
            Some(request) => request.expiry().map_or(Self::Hidden, Self::Timed),
        }
    }

    pub(super) fn gone_label(self, now: u64) -> Option<&'static str> {
        match self {
            Self::NoRequest => Some("没有提示缓存"),
            Self::Timed(c) if c.phase(now) == CachePhase::Expired => Some(if c.estimated {
                "提示缓存可能已过期"
            } else {
                "提示缓存已过期"
            }),
            _ => None,
        }
    }

    pub(super) fn end_mark(self, now: u64, unread: bool) -> EndMark {
        if let Self::Timed(c) = self
            && c.phase(now) == CachePhase::Ending
        {
            let minutes = c.left(now) / MINUTE;
            let caption = match (minutes, c.estimated) {
                (0, false) => "提示缓存将在一分钟内过期".into(),
                (0, true) => "提示缓存可能在一分钟内过期".into(),
                (_, true) => format!("提示缓存约 {minutes} 分钟后过期"),
                _ => format!("提示缓存 {minutes} 分钟后过期"),
            };
            return EndMark::Expiring(caption);
        }
        if unread {
            EndMark::Unread
        } else {
            EndMark::Empty
        }
    }

    fn card_text(self, now: u64) -> Option<(String, bool)> {
        let c = match self {
            Self::NoRequest => return Some(("无".into(), false)),
            Self::Timed(c) => c,
            Self::Hidden => return None,
        };
        let phase = c.phase(now);
        if phase == CachePhase::Expired {
            return Some((
                if c.estimated {
                    "可能已过期"
                } else {
                    "已过期"
                }
                .into(),
                false,
            ));
        }
        let left = c.left(now);
        let minutes = if left < 60 * MINUTE {
            left.div_ceil(MINUTE)
        } else {
            left / MINUTE
        };
        let value = if minutes >= 60 {
            format!("{minutes}:00")
        } else {
            format!("{minutes} 分钟")
        };
        Some((
            format!("{}还剩 {value}", if c.estimated { "大约" } else { "" }),
            phase == CachePhase::Ending,
        ))
    }

    pub(super) fn footer(self, now: u64, cx: &gpui_kit::App) -> Option<Div> {
        let (text, ending) = self.card_text(now)?;
        Some(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .font_features(tabular_numbers())
                .child("缓存")
                .when(ending, |line| line.child(ring(cx)))
                .child(div().text_color(cx.theme().foreground).child(text)),
        )
    }

    /// Rounded-down minutes name the last-minutes ring; the card rounds up.
    /// The one millisecond after a whole minute matters only for the former.
    pub(super) fn next_change(self, now: u64, preview: bool) -> Option<u64> {
        let Self::Timed(c) = self else { return None };
        let end = c.requested_ms.saturating_add(c.ttl_ms);
        let left = end.saturating_sub(now);
        let phase_change = match c.phase(now) {
            CachePhase::Expired => return None,
            CachePhase::Warm => end.saturating_sub(c.ending_window()),
            CachePhase::Ending if !preview && left >= MINUTE => {
                now.saturating_add(left % MINUTE + 1).min(end)
            }
            CachePhase::Ending => end,
        };
        if !preview {
            return Some(phase_change);
        }
        let step = if left > 60 * MINUTE {
            left % MINUTE + 1
        } else {
            (left - 1) % MINUTE + 1
        };
        Some(phase_change.min(now.saturating_add(step)))
    }
}

pub(super) enum EndMark {
    Empty,
    Unread,
    Expiring(String),
}

pub(super) fn ring(cx: &gpui_kit::App) -> Div {
    div()
        .size(px(8.))
        .flex_shrink_0()
        .rounded_full()
        .border(px(1.5))
        .border_color(cx.theme().warning)
}

#[derive(Default)]
pub(super) struct CacheWake {
    at: Option<u64>,
    task: Option<Task<()>>,
}

impl CacheWake {
    /// Keyed GPUI state notifies its owning view and drops its timer on unmount.
    pub(super) fn arm(
        key: impl Into<ElementId>,
        at: Option<u64>,
        w: &mut Window,
        cx: &mut gpui_kit::App,
    ) {
        let wake = w.use_keyed_state(key, cx, |_, _| Self::default());
        if wake.read(cx).at == at {
            return;
        }
        wake.update(cx, |wake, cx| {
            wake.at = at;
            wake.task = at.map(|at| {
                cx.spawn(async move |weak, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(at.saturating_sub(now_ms())))
                        .await;
                    let _ = weak.update(cx, |wake, cx| {
                        wake.at = None;
                        cx.notify();
                    });
                })
            });
        });
    }
}

pub(super) struct RowClock {
    now: u64,
    next: Option<u64>,
}

impl RowClock {
    pub(super) fn new() -> Self {
        Self {
            now: now_ms(),
            next: None,
        }
    }
    pub(super) fn observe(&mut self, cache: RowCache) -> u64 {
        if let Some(at) = cache.next_change(self.now, false) {
            self.next = Some(self.next.map_or(at, |old| old.min(at)));
        }
        self.now
    }
    pub(super) fn arm(self, w: &mut Window, cx: &mut gpui_kit::App) {
        CacheWake::arm("sidebar-cache-phases", self.next, w, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{CacheExpiry, EndMark, MINUTE, PromptCache, RowCache};

    #[test]
    fn marks_distinguish_no_request_unknown_lifetime_and_a_busy_chat() {
        let request = PromptCache {
            requested_ms: 500,
            ttl_ms: None,
            estimated_ttl_ms: None,
        };
        assert_eq!(
            RowCache::from_request(None, false).gone_label(600),
            Some("没有提示缓存")
        );
        assert_eq!(
            RowCache::from_request(Some(request), false),
            RowCache::Hidden
        );
        assert_eq!(RowCache::from_request(None, true), RowCache::Hidden);
        assert_eq!(
            RowCache::from_request(
                Some(PromptCache {
                    ttl_ms: Some(MINUTE),
                    ..request
                }),
                true
            ),
            RowCache::Hidden
        );
        assert!(RowCache::Hidden.card_text(600).is_none());
    }

    #[test]
    fn phase_deadlines_and_rounded_labels_match_the_visible_row_and_card() {
        let start = 1000;
        let expiry = CacheExpiry {
            requested_ms: start,
            ttl_ms: 60 * MINUTE,
            estimated: true,
        };
        let cache = RowCache::Timed(expiry);
        let end = start + expiry.ttl_ms;
        let ending = end - 5 * MINUTE;
        assert_eq!(
            cache.card_text(start),
            Some(("大约还剩 60:00".into(), false))
        );
        assert_eq!(cache.next_change(start, true), Some(start + MINUTE));
        assert_eq!(cache.next_change(start, false), Some(ending));
        assert!(matches!(cache.end_mark(ending - 1, true), EndMark::Unread));
        assert!(
            matches!(cache.end_mark(ending, true), EndMark::Expiring(label) if label.contains('5'))
        );
        assert_eq!(cache.next_change(ending, false), Some(ending + 1));
        assert_eq!(
            cache.next_change(ending + 1, false),
            Some(ending + MINUTE + 1)
        );
        assert_eq!(cache.next_change(ending + 1, true), Some(ending + MINUTE));
        assert_eq!(
            cache.card_text(end - 1),
            Some(("大约还剩 1 分钟".into(), true))
        );
        assert_eq!(cache.next_change(end - 1, false), Some(end));
        assert_eq!(cache.gone_label(end), Some("提示缓存可能已过期"));
        assert!(matches!(cache.end_mark(end, true), EndMark::Unread));
        assert_eq!(cache.next_change(end, true), None);
        let exact = RowCache::Timed(CacheExpiry {
            ttl_ms: 5 * MINUTE,
            estimated: false,
            ..expiry
        });
        assert_eq!(exact.next_change(start, false), Some(start + 4 * MINUTE));
        assert_eq!(exact.gone_label(start + 5 * MINUTE), Some("提示缓存已过期"));
    }
}
