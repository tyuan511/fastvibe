use super::*;
use transcript::playback::VideoFrame;

pub(super) struct Layers {
    pub previous: Option<AnyElement>,
    pub current: Option<AnyElement>,
}

pub(super) enum Still {
    Picture(Arc<Image>),
    Video(Arc<RenderImage>),
}
impl Still {
    fn image(&self) -> AnyElement {
        match self {
            Self::Picture(p) => img(p.clone()).size_full().into_any_element(),
            Self::Video(p) => img(p.clone()).size_full().into_any_element(),
        }
    }
    fn release(self, cx: &mut gpui_kit::App, w: Option<&mut Window>) {
        match self {
            Self::Picture(p) => p.remove_asset(cx),
            Self::Video(p) => cx.drop_image(p, w),
        }
    }
}

pub(super) struct FadeFrame {
    buffer: VideoFrame,
    image: Arc<RenderImage>,
}

fn layer(pose: Pose, content: AnyElement, foreground: bool) -> AnyElement {
    let clip = pose.clip();
    let rect = pose.rect;
    div()
        .absolute()
        .left(px(clip.x))
        .top(px(clip.y))
        .w(px(clip.w))
        .h(px(clip.h))
        .when(foreground, |d| d.occlude())
        .overflow_hidden()
        .opacity(pose.alpha)
        .child(
            div()
                .absolute()
                .left(px(rect.x - clip.x))
                .top(px(rect.y - clip.y))
                .w(px(rect.w))
                .h(px(rect.h))
                .child(content),
        )
        .into_any_element()
}

impl PictureViewer {
    fn show_origin(&mut self, cx: &mut gpui_kit::App) {
        if let Some(a) = self.hidden_anchor.take() {
            Anchor::hide(&a, false, cx);
        }
    }
    fn hide_origin(&mut self, anchor: &Entity<Anchor>, cx: &mut gpui_kit::App) {
        self.show_origin(cx);
        let weak = anchor.downgrade();
        Anchor::hide(&weak, true, cx);
        self.hidden_anchor = Some(weak);
    }
    pub(super) fn clear_motion(&mut self, cx: &mut gpui_kit::App, mut w: Option<&mut Window>) {
        self.show_origin(cx);
        if let Some((_, old)) = self.outgoing.take() {
            // Two occurrences of the same bytes can share GPUI's decoded image cache.
            let in_use = matches!((&old,&self.loaded),(Still::Picture(a),Some(Ok(b))) if a.id()==b.image.id());
            if !in_use {
                old.release(cx, w.as_deref_mut());
            }
        }
        if let Some(old) = self.fade_frame.take() {
            cx.drop_image(old.image, w);
        }
    }

    fn stage_top() -> f32 {
        logical_width(
            MAIN_HEADER_HEIGHT
                + if cfg!(target_os = "macos") {
                    px(0.)
                } else {
                    gpui_kit::component::TITLE_BAR_HEIGHT
                },
        )
    }
    fn media_pose(&self, w: &mut Window, cx: &mut Context<Self>) -> Option<Pose> {
        if let Some(stage) = self.stage(w) {
            // The decoder may still be preparing the image after the file read finished.
            self.loaded
                .as_ref()?
                .as_ref()
                .ok()?
                .image
                .clone()
                .use_render_image(w, cx)?;
            let scale = self.camera.scale(stage);
            let pan = self.camera.offset(stage);
            return Some(Pose::full(Rect::centered(
                stage.image.width * scale,
                stage.image.height * scale,
                stage.room.width / 2. + pan.x,
                stage.room.height / 2. + pan.y,
            )));
        }
        if let Some(player) = &self.player {
            let p = player.read(cx);
            if !p.frame_ready() {
                return None;
            }
            let (width, height, _) = p.facts()?;
            let room = w.viewport_size();
            let bounds = transcript::playback::expanded_bounds(
                room,
                width as f32,
                width as f32 / height as f32,
            );
            return Some(Pose::full(Rect {
                x: bounds.origin.x,
                y: bounds.origin.y,
                w: bounds.size.width,
                h: bounds.size.height,
            }));
        }
        None
    }

    pub(super) fn chrome_opacity(&self, now: Instant) -> f32 {
        if let Phase::Closing { at, chrome, .. } = self.phase {
            chrome * (1. - motion::progress(at, motion::CHROME, now))
        } else {
            motion::progress(self.opened, motion::CHROME, now)
        }
    }

    fn take_still(&mut self, cx: &mut Context<Self>) -> Option<Still> {
        if let Some(Ok(loaded)) = self.loaded.take() {
            return Some(Still::Picture(loaded.image));
        }
        if let Some(buffer) = self.video_buffer(cx) {
            return buffer.still().map(Still::Video);
        }
        None
    }

    pub(super) fn begin_step(&mut self, next: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.clear_motion(cx, Some(w));
        if let Some(pose) = self.last_pose.take() {
            self.outgoing = self.take_still(cx).map(|s| (pose, s));
        }
        self.opening_anchor = None;
        self.revealed = None;
        self.phase = Phase::Stepping {
            at: Instant::now(),
            direction: if next > self.index { 1. } else { -1. },
        };
    }

    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Closing { .. }) {
            return;
        }
        let now = Instant::now();
        let chrome = self.chrome_opacity(now);
        let from = self.last_pose;
        if let Phase::Stepping { at, direction } = self.phase
            && let Some((previous, _)) = &mut self.outgoing
        {
            let step = motion::Step::new(
                motion::progress(at, motion::FLIGHT, now),
                direction,
                cx.reduce_motion(),
            );
            *previous = step.leave(*previous);
        }
        let anchor = self
            .pane
            .upgrade()
            .and_then(|pane| pane.read(cx).media_anchors.find(&self.item, None, cx));
        let target = anchor.and_then(|a| a.read(cx).origin(&self.item).map(|o| (a, o)));
        self.show_origin(cx);
        let (to, duration) = if let (Some(start), Some((anchor, origin))) =
            (from, target.filter(|_| !cx.reduce_motion()))
        {
            self.hide_origin(&anchor, cx);
            (
                Some(start.thumbnail(origin, Self::stage_top())),
                motion::FLIGHT,
            )
        } else {
            (from.map(|p| p.faded(0.)), motion::FADE)
        };
        self.phase = Phase::Closing {
            at: now,
            from,
            to,
            duration,
            chrome,
        };
        self.dragging = None;
        cx.notify();
    }

    fn video_buffer(&self, cx: &mut Context<Self>) -> Option<VideoFrame> {
        self.player
            .as_ref()?
            .update(cx, |player, cx| player.motion_frame(cx))
    }

    fn moving_content(
        &mut self,
        pose: Pose,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if let Some(Ok(p)) = &self.loaded {
            return Some(layer(
                pose,
                img(p.image.clone()).size_full().into_any_element(),
                true,
            ));
        }
        if let Some(buffer) = self.video_buffer(cx) {
            if VideoFrame::NEEDS_FADE_TEXTURE && pose.alpha < 1. {
                if self
                    .fade_frame
                    .as_ref()
                    .is_none_or(|prev| !prev.buffer.same(&buffer))
                {
                    if let Some(old) = self.fade_frame.take() {
                        cx.drop_image(old.image, Some(w));
                    }
                    if let Some(image) = buffer.still() {
                        self.fade_frame = Some(FadeFrame {
                            buffer: buffer.clone(),
                            image,
                        });
                    }
                }
                if let Some(f) = &self.fade_frame {
                    return Some(layer(
                        pose,
                        img(f.image.clone()).size_full().into_any_element(),
                        true,
                    ));
                }
            }
            return Some(layer(pose, buffer.element(), true));
        }
        None
    }

    pub(super) fn motion_layers(
        &mut self,
        now: Instant,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Layers {
        let full = self.media_pose(w, cx);
        if matches!(self.phase, Phase::Waiting) && full.is_some() {
            // The inline video element becomes a measured placeholder when its player moves.
            let anchor = self.opening_anchor.as_ref().and_then(|old| {
                old.upgrade()
                    .filter(|a| a.read(cx).origin(&self.item).is_some())
                    .or_else(|| {
                        self.pane
                            .upgrade()?
                            .read(cx)
                            .media_anchors
                            .find(&self.item, None, cx)
                    })
            });
            let origin = anchor
                .as_ref()
                .and_then(|a| a.read(cx).origin(&self.item))
                .filter(|_| !cx.reduce_motion());
            if let Some(a) = anchor.as_ref().filter(|_| origin.is_some()) {
                self.hide_origin(a, cx);
            }
            let duration = if origin.is_some() {
                motion::FLIGHT
            } else if self.opening_anchor.is_some() {
                motion::CHROME
            } else {
                motion::FADE
            };
            self.phase = Phase::Opening {
                at: now,
                origin,
                duration,
            };
        }
        let mut previous = None;
        let mut pose = full;
        let mut done = false;
        match self.phase {
            Phase::Waiting | Phase::Open => {}
            Phase::Opening {
                at,
                origin,
                duration,
            } => {
                let t = motion::progress(at, duration, now);
                if t >= 1. {
                    done = true;
                } else {
                    pose = full.map(|p| {
                        if let Some(o) = origin.filter(|_| !cx.reduce_motion()) {
                            p.thumbnail(o, Self::stage_top())
                                .between(p, motion::ease(t))
                        } else {
                            p.faded(motion::ease(t))
                        }
                    });
                }
            }
            Phase::Stepping { at, direction } => {
                let t = motion::progress(at, motion::FLIGHT, now);
                let step = motion::Step::new(t, direction, cx.reduce_motion());
                if let Some((p, still)) = &self.outgoing {
                    previous = Some(layer(step.leave(*p), still.image(), false));
                }
                pose = full.map(|p| {
                    let reveal = *self.revealed.get_or_insert(now);
                    let inner = motion::ease(motion::progress(reveal, motion::FADE, now));
                    step.enter(p, inner)
                });
                done = t >= 1. && pose.is_none_or(|p| p.alpha >= 1.);
            }
            Phase::Closing {
                at,
                from,
                to,
                duration,
                ..
            } => {
                let t = motion::progress(at, duration, now);
                let f = motion::ease(t);
                pose = from.zip(to).map(|(a, b)| a.between(b, f));
                if let Some((p, still)) = &self.outgoing {
                    previous = Some(layer(p.faded(p.alpha * (1. - f)), still.image(), false));
                }
                if t >= 1. {
                    let view = cx.weak_entity();
                    w.defer(cx, move |w, cx| {
                        let _ = view.update(cx, |s, cx| s.finish_close(w, cx));
                    });
                }
            }
        }
        if done {
            self.clear_motion(cx, Some(w));
            self.phase = if full.is_some() {
                Phase::Open
            } else {
                Phase::Waiting
            };
            previous = None;
        }
        let moving = matches!(
            self.phase,
            Phase::Opening { .. } | Phase::Stepping { .. } | Phase::Closing { .. }
        );
        if moving || self.chrome_opacity(now) < 1. && !matches!(self.phase, Phase::Closing { .. }) {
            w.request_animation_frame();
        }
        self.last_pose = pose;
        let current = if moving {
            pose.and_then(|p| self.moving_content(p, w, cx))
        } else {
            None
        };
        Layers { previous, current }
    }
}
