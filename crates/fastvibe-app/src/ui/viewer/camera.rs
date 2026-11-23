//! Image placement in logical pixels. Wheel and pinch keep the point under the pointer fixed.
use gpui_kit::{Point, Size, point};

#[derive(Default, Clone, Copy)]
pub(super) struct Camera {
    zoom: Option<f32>,
    pan: Point<f32>,
}
#[derive(Clone, Copy)]
pub(super) struct Stage {
    pub image: Size<f32>,
    pub room: Size<f32>,
}
impl Stage {
    pub fn fit(self) -> f32 {
        (((self.room.width - 96.) / self.image.width)
            .min((self.room.height - 96.) / self.image.height))
        .clamp(0.001, 1.)
    }
    fn reach(length: f32, room: f32) -> f32 {
        if length <= room {
            0.
        } else {
            (length - room) / 2. + 24.
        }
    }
}
impl Camera {
    pub fn scale(self, stage: Stage) -> f32 {
        self.zoom
            .unwrap_or_else(|| stage.fit())
            .clamp(stage.fit(), 8.)
    }
    pub fn offset(self, stage: Stage) -> Point<f32> {
        let z = self.scale(stage);
        let x = Stage::reach(stage.image.width * z, stage.room.width);
        let y = Stage::reach(stage.image.height * z, stage.room.height);
        point(self.pan.x.clamp(-x, x), self.pan.y.clamp(-y, y))
    }
    pub fn shift(&mut self, delta: Point<f32>, stage: Stage) {
        self.pan = self.offset(stage) + delta;
        self.pan = self.offset(stage);
    }
    pub fn zoom_to(&mut self, target: f32, anchor: Point<f32>, stage: Stage) {
        let next = target.clamp(stage.fit(), 8.);
        if next <= stage.fit() {
            *self = Self::default();
            return;
        }
        let factor = next / self.scale(stage);
        let old = self.offset(stage);
        self.zoom = Some(next);
        self.pan = point(
            anchor.x - (anchor.x - old.x) * factor,
            anchor.y - (anchor.y - old.y) * factor,
        );
        self.pan = self.offset(stage);
    }
    pub fn toggle(&mut self, anchor: Point<f32>, stage: Stage) {
        self.zoom_to(
            if self.scale(stage) > stage.fit() {
                stage.fit()
            } else {
                1.
            },
            anchor,
            stage,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Camera, Stage};
    use gpui_kit::{point, size};
    #[test]
    fn fitting_leaves_margins_and_zoom_keeps_the_pointer_over_the_same_pixel() {
        let stage = Stage {
            image: size(1000., 500.),
            room: size(596., 396.),
        };
        let mut c = Camera::default();
        assert_eq!(c.scale(stage), 0.5);
        c.toggle(point(40., 20.), stage);
        assert_eq!(c.scale(stage), 1.);
        assert_eq!(c.offset(stage), point(-40., -20.));
        c.shift(point(10000., -10000.), stage);
        assert_eq!(c.offset(stage), point(226., -76.));
        c.zoom_to(999., point(0., 0.), stage);
        assert_eq!(c.scale(stage), 8.);
        c.toggle(point(0., 0.), stage);
        assert_eq!(c.offset(stage), point(0., 0.));
        let wider = Stage {
            room: size(1500., 2000.),
            ..stage
        };
        assert_eq!(c.scale(wider), 1.);
    }
}
