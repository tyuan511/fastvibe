//! The same nine-dot status mark follows the current work in either transcript.
use super::*;
use gpui_kit::base::motion::Easing;

#[derive(Clone, Copy)]
pub(super) enum TurnDots {
    Working,
    Thinking,
    Reading,
    Searching,
    Fetching,
    Editing,
    Writing,
    Compacting,
    Waiting,
}

#[derive(Clone, Copy)]
pub(super) enum DotGrid {
    Inline,
    Jump,
}

impl DotGrid {
    // Each icon has its own viewBox, spacing and stroke weight.
    fn metrics(self) -> (f32, f32, f32, f32) {
        match self {
            Self::Inline => (12., 2., 4., 1.4),
            Self::Jump => (16., 3., 5., 1.6),
        }
    }
}

impl TurnDots {
    pub(super) fn render(self, cx: &gpui_kit::App) -> impl IntoElement + use<> {
        self.render_on(DotGrid::Inline, cx)
    }

    pub(super) fn render_on(self, grid: DotGrid, cx: &gpui_kit::App) -> impl IntoElement + use<> {
        let (id, ms) = match self {
            Self::Working => ("working", 960),
            Self::Thinking => ("thinking", 2000),
            Self::Reading => ("reading", 1500),
            Self::Searching => ("searching", 1600),
            Self::Fetching => ("fetching", 1200),
            Self::Editing => ("editing", 1400),
            Self::Writing => ("writing", 1800),
            Self::Compacting => ("compacting", 1200),
            Self::Waiting => ("waiting", 1400),
        };
        let ink = cx.theme().progress_bar;
        let (side, ..) = grid.metrics();
        div().size(px(side)).flex_shrink_0().with_animation(
            id,
            Animation::new(Duration::from_millis(ms)).repeat(),
            move |element, progress| {
                element.child(dot_grid(grid, ink, move |cell| {
                    let radius = if matches!(self, Self::Waiting) && cell == 4 {
                        1. + 0.45 * Easing::EaseInOut.sample(1. - (2. * progress - 1.).abs())
                    } else {
                        1.
                    };
                    let opacity = if matches!((grid, self, cell), (DotGrid::Jump, Self::Working, 4))
                    {
                        1.
                    } else {
                        self.opacity(cell, progress)
                    };
                    (opacity, radius)
                }))
            },
        )
    }

    fn opacity(self, cell: usize, t: f32) -> f32 {
        let x = (cell % 3) as f32;
        let y = (cell / 3) as f32;
        // The delay belongs to each dot. At reduced motion GPUI holds the first frame.
        let cycle = |delay: f32| (t - delay).rem_euclid(1.);
        let trail = |delay| (1. - cycle(delay) / 0.4).max(0.);
        let intensity = match self {
            Self::Waiting => f32::from(cell == 4),
            Self::Working if cell == 4 => 0.,
            Self::Working => trail([0., 1., 2., 7., 0., 3., 6., 5., 4.][cell] / 8.),
            Self::Thinking => {
                let offset = [0., 0.53, 0.21, 0.78, 0.37, 0.91, 0.12, 0.66, 0.45][cell];
                let pulse = (1. - ((cycle(1. - offset) - 0.15) / 0.15).abs()).max(0.);
                Easing::EaseInOut.sample(pulse)
            }
            Self::Reading => trail((y * 1.2 + x * 0.3) / 3.6),
            Self::Searching => {
                let offset = cycle(x / 4.);
                let (distance, midway) = if cell % 3 == 1 {
                    ((t.rem_euclid(0.5) - 0.25).abs(), 0.36)
                } else {
                    (offset.min(1. - offset), 0.74)
                };
                // The centre column crosses twice. Each half sweep has a distinct midpoint.
                return if distance <= 0.125 {
                    1. + (midway - 1.) * (distance * 8.)
                } else {
                    midway + (0.22 - midway) * ((distance - 0.125) * 8.).min(1.)
                };
            }
            Self::Editing => {
                Easing::EaseInOut.sample(1. - (cycle((cell % 2) as f32 / 2.) * 2. - 1.).abs())
            }
            Self::Writing => ((0.62 - cycle(cell as f32 * 0.05)) / 0.07).clamp(0., 1.),
            Self::Compacting => trail((std::f32::consts::SQRT_2 - (x - 1.).hypot(y - 1.)) / 2.6),
            Self::Fetching => trail((x - 1.).hypot(y - 1.) / 2.6),
        };
        0.22 + 0.78 * intensity
    }
}

pub(super) fn dot_grid(
    grid: DotGrid,
    ink: Hsla,
    style: impl Fn(usize) -> (f32, f32) + 'static,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            let (side, first, step, radius) = grid.metrics();
            let unit = bounds.size.width / side;
            for cell in 0..9 {
                let (opacity, scale) = style(cell);
                let r = unit * (radius * scale);
                let x = unit * (first + step * (cell % 3) as f32) - r;
                let y = unit * (first + step * (cell / 3) as f32) - r;
                let dot = Bounds::new(bounds.origin + point(x, y), size(r * 2., r * 2.));
                w.paint_quad(fill(dot, ink.opacity(opacity)).corner_radii(r));
            }
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::TurnDots;

    #[test]
    fn search_grid_crosses_the_center_twice_per_sweep() {
        for (cell, time, alpha) in [
            (0, 0., 1.),
            (0, 0.125, 0.74),
            (0, 0.25, 0.22),
            (1, 0.125, 0.36),
            (1, 0.25, 1.),
            (1, 0.5, 0.22),
            (1, 0.75, 1.),
            (2, 0.375, 0.74),
            (2, 0.5, 1.),
        ] {
            assert!((TurnDots::Searching.opacity(cell, time) - alpha).abs() < 0.0001);
        }
    }
}
