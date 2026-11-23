//! Geometry and motion of the cards tucked under the composer. Measurements are logical pixels.
use std::time::{Duration, Instant};

pub(super) const TAB: f32 = 58.;
pub(super) const TUCK: f32 = 26.;
const ROW: f32 = 46.;
const STEP: f32 = 34.;
const PEEK: f32 = 6.;
const INSET: f32 = 12.;
const SHOWN: usize = 3;
const FADE: [f32; SHOWN] = [1., 0.74, 0.54];

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn unit(n: f32) -> f32 {
    n.clamp(0., 1.)
}
fn max_offset(count: usize) -> f32 {
    count.saturating_sub(SHOWN) as f32
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Layer {
    pub y: f32,
    pub inset: f32,
    pub height: f32,
    pub padding: f32,
    pub shape: f32,
    pub content: f32,
    pub front: f32,
    pub alpha: f32,
}

impl Layer {
    pub(super) fn at(index: usize, offset: f32, fan: f32) -> Self {
        let depth = index.min(2) as f32;
        let pos = index as f32 - offset;
        let front = unit(1. - pos.abs());
        let (y, back, shape, content, alpha) = if pos < 0. {
            (-pos * STEP, 0., 0., unit(1. + pos * 1.4), unit(1. + pos))
        } else if pos <= 2. {
            let lo = pos.floor() as usize;
            (
                -pos * STEP,
                pos,
                pos.min(1.),
                mix(FADE[lo], FADE[(lo + 1).min(2)], pos.fract()),
                1.,
            )
        } else {
            let past = pos - 2.;
            (
                -2. * STEP - past.min(3.) * PEEK,
                2. + past.min(3.),
                1.,
                FADE[2] * unit(1. - past),
                unit(3. - past),
            )
        };
        let shape = shape * fan;
        Self {
            y: mix(-depth * PEEK, y, fan),
            inset: mix(depth, back, fan) * INSET,
            height: mix(TAB, ROW, shape),
            padding: mix(TUCK, ROW - STEP, shape),
            shape,
            content: mix(f32::from(index == 0), content, fan),
            front: mix(f32::from(index == 0), front, fan),
            alpha: mix(f32::from(index < SHOWN), alpha, fan),
        }
    }
    pub(super) fn tint(self) -> f32 {
        (self.inset / INSET).min(3.) * 0.2
    }
}

#[derive(Default)]
pub(super) struct Motion {
    pub fan: f32,
    pub offset: f32,
    open: bool,
    from: f32,
    began: Option<Instant>,
    target: f32,
    last_tick: Option<Instant>,
    last_wheel: Option<Instant>,
    count: usize,
}

impl Motion {
    pub(super) fn hit_height(&self) -> f32 {
        if self.open {
            self.count.min(SHOWN) as f32 * STEP + 40. - TUCK
        } else {
            TAB - TUCK
        }
    }

    pub(super) fn scrolling(&self) -> bool {
        self.last_wheel.is_some() || self.offset != self.target
    }

    /// GPUI scroll deltas are positive toward earlier screen coordinates, where later cards sit.
    pub(super) fn wheel(&mut self, delta: f32, precise: bool, now: Instant) {
        let max = max_offset(self.count);
        if max == 0. || delta == 0. {
            return;
        }
        if !precise || delta.abs() >= 50. {
            self.target = (self.target.round() + delta.signum()).clamp(0., max);
        } else {
            let travel = delta / 44.;
            let next = self.target + travel;
            self.target = if (0. ..=max).contains(&next) {
                next
            } else {
                (self.target + travel * 0.3).clamp(-0.3, max + 0.3)
            };
        }
        self.last_wheel = Some(now);
        self.last_tick.get_or_insert(now);
    }

    pub(super) fn reveal(&mut self, index: usize) {
        let i = index as f32;
        self.offset = self
            .offset
            .clamp((i - 2.).max(0.), i)
            .clamp(0., max_offset(self.count));
        self.target = self.offset;
        self.last_wheel = None;
        self.last_tick = None;
    }

    pub(super) fn advance(
        &mut self,
        now: Instant,
        open: bool,
        count: usize,
        reduced: bool,
    ) -> bool {
        if self.count != count {
            self.count = count;
            self.target = self.target.clamp(0., max_offset(count));
            self.offset = self.offset.clamp(0., max_offset(count));
        }
        if self.open != open {
            self.open = open;
            self.from = self.fan;
            self.began = Some(now);
            if !open {
                self.target = self.offset;
                self.last_tick = None;
                self.last_wheel = None;
            }
        }
        if let Some(start) = self.began {
            let t = now.duration_since(start).as_secs_f32() / 0.340;
            if reduced || t >= 1. {
                self.fan = f32::from(open);
                self.began = None;
                if !open {
                    self.target = 0.;
                    self.offset = 0.;
                }
            } else {
                self.fan = mix(
                    self.from,
                    f32::from(open),
                    gpui_kit::base::animation::cubic_bezier(0.22, 1., 0.36, 1.)(t),
                );
            }
        }
        if self
            .last_wheel
            .is_some_and(|t| now.duration_since(t) >= Duration::from_millis(140))
        {
            self.target = self.target.round().clamp(0., max_offset(count));
            self.last_wheel = None;
        }
        if let Some(last) = self.last_tick {
            let rate = 1. - (-now.duration_since(last).as_secs_f32() / 0.070).exp();
            self.offset = mix(self.offset, self.target, rate);
            if reduced || (self.target - self.offset).abs() < 0.002 {
                self.offset = self.target;
            }
            self.last_tick = self.scrolling().then_some(now);
        }
        self.began.is_some() || self.scrolling()
    }

    /// A fractional offset can expose a leaving card and up to three peeks above the last row.
    pub(super) fn visible(&self) -> Vec<usize> {
        let around =
            self.offset.floor().max(0.) as usize..(self.offset.ceil() as usize + 5).min(self.count);
        let mut visible = Vec::with_capacity(10);
        if self.fan < 1. {
            visible.extend(0..self.count.min(SHOWN));
        }
        if self.fan > 0. {
            visible.extend(around);
        }
        visible.sort_unstable();
        visible.dedup();
        visible.retain(|&i| Layer::at(i, self.offset, self.fan).alpha > 0.);
        visible
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(value: f32, expected: f32) {
        assert!((value - expected).abs() < 0.0001, "{value} != {expected}");
    }

    #[test]
    fn collapsed_tabs_open_into_three_readable_rows_with_two_more_peeks() {
        let t = Instant::now();
        let mut motion = Motion::default();
        motion.advance(t, false, 1000, false);
        assert_eq!(motion.visible(), [0, 1, 2]);
        for index in 0..3 {
            let p = Layer::at(index, 0., 0.);
            near(p.y, -(index as f32) * 6.);
            near(p.inset, index as f32 * 12.);
            near(p.height - p.padding, 32.);
            near(p.content, f32::from(index == 0));
        }
        assert!(!motion.advance(t, true, 1000, true));
        near(motion.hit_height(), 116.);
        assert_eq!(motion.visible(), [0, 1, 2, 3, 4]);
        for (i, (y, opacity)) in [(0., 1.), (-34., 0.74), (-68., 0.54), (-74., 0.), (-80., 0.)]
            .into_iter()
            .enumerate()
        {
            let p = Layer::at(i, 0., 1.);
            near(p.y, y);
            near(p.content, opacity);
            near(p.inset, i as f32 * 12.);
            near(p.height, if i == 0 { 58. } else { 46. });
        }
        motion.reveal(999);
        assert_eq!(motion.visible(), [997, 998, 999]);
        assert!(Layer::at(999, motion.offset, 1.).content > 0.3);
        motion.advance(t, true, 2, true);
        assert_eq!(motion.visible(), [0, 1]);
        near(motion.offset, 0.);
    }

    #[test]
    fn fractional_scroll_interpolates_both_rows_and_settles_after_release() {
        let t = Instant::now();
        let mut motion = Motion::default();
        motion.advance(t, true, 10, true);
        motion.wheel(22., true, t);
        motion.advance(t + Duration::from_millis(70), true, 10, false);
        near(motion.offset, 0.5 * (1. - (-1_f32).exp()));
        motion.advance(t + Duration::from_millis(139), true, 10, true);
        near(motion.offset, 0.5);
        let leaving = Layer::at(0, motion.offset, 1.);
        near(leaving.y, 17.);
        near(leaving.alpha, 0.5);
        near(leaving.content, 0.3);
        let next = Layer::at(1, motion.offset, 1.);
        near(next.y, -17.);
        near(next.inset, 6.);
        near(next.content, 0.87);
        assert!(motion.scrolling());
        motion.advance(t + Duration::from_millis(140), true, 10, true);
        near(motion.offset, 1.);
        assert!(!motion.scrolling());
        motion.wheel(3., false, t + Duration::from_millis(200));
        motion.advance(t + Duration::from_millis(201), true, 10, true);
        near(motion.offset, 2.);
    }

    #[test]
    fn overscroll_springs_back_and_folding_resets_the_front() {
        let t = Instant::now();
        let mut motion = Motion::default();
        motion.advance(t, true, 7, true);
        motion.wheel(-44., true, t);
        motion.advance(t, true, 7, true);
        near(motion.offset, -0.3);
        motion.advance(t + Duration::from_millis(150), true, 7, true);
        near(motion.offset, 0.);
        motion.reveal(6);
        let close = t + Duration::from_millis(160);
        assert!(motion.advance(close, false, 7, false));
        assert!(motion.advance(close + Duration::from_millis(100), false, 7, false));
        assert!(motion.fan > 0. && motion.fan < 1.);
        assert!(motion.visible().contains(&0));
        assert!(!motion.advance(close + Duration::from_millis(341), false, 7, false));
        near(motion.offset, 0.);
        assert_eq!(motion.visible(), [0, 1, 2]);
    }
}
