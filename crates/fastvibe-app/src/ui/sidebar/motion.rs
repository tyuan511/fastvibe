//! Keep a departing row's slot until its visible exit finishes.
use super::*;
use fastvibe_core::Session;
use resvg::{tiny_skia, usvg};
use std::{rc::Rc, time::Instant};

const MAX_DUST_ROWS: usize = 6;
const STAGGER: f32 = 0.040;
const SWEEP: f32 = 0.320;
const JITTER: f32 = 0.110;
const LIFE: f32 = 0.620;
const FADE: f32 = 0.150;
const RETURN: f32 = 0.180;

#[derive(Default)]
pub(in crate::ui) struct RowMotion {
    frame: Option<(ScrollHandle, Vec<(Uuid, usize)>)>,
    exits: HashMap<Uuid, Exit>,
    returning: HashMap<Uuid, (Instant, bool)>,
}

impl RowMotion {
    pub(super) fn warm_fonts(&self, ids: &[Uuid], window: &Window, cx: &Context<App>) {
        if cx.reduce_motion()
            || !window.is_visible()
            || !self
                .frame
                .as_ref()
                .is_some_and(|(_, rows)| rows.iter().any(|(id, _)| ids.contains(id)))
        {
            return;
        }
        cx.background_spawn(async {
            std::sync::LazyLock::force(&crate::assets::VECTOR_FONTS);
        })
        .detach();
    }

    pub(super) fn remember_layout(&mut self, scroll: ScrollHandle, rows: Vec<(Uuid, usize)>) {
        self.frame = Some((scroll, rows));
    }

    pub(super) fn update(&mut self, now: Instant, snapshot: &fastvibe_core::repository::Snapshot) {
        self.exits.retain(|id, exit| {
            exit.alive(now) && !snapshot.sessions.iter().any(|s| s.id == *id && !s.archived)
        });
        self.returning
            .retain(|_, (start, _)| seconds(now, *start) < RETURN);
    }

    pub(super) fn sessions(&self, now: Instant) -> impl Iterator<Item = &Session> {
        self.exits
            .values()
            .filter(move |row| row.height(now) > 0.)
            .map(|row| &row.session)
    }

    pub(super) fn leaving(&self, id: Uuid, now: Instant, cx: &gpui_kit::App) -> Option<Div> {
        self.exits.get(&id).map(|exit| exit.element(now, cx))
    }

    pub(super) fn reveal(&self, id: Uuid, now: Instant, row: AnyElement) -> AnyElement {
        let Some(&(start, reduced)) = self.returning.get(&id) else {
            return row;
        };
        let progress = ease_out(seconds(now, start) / RETURN);
        div()
            .relative()
            .w_full()
            .flex_shrink_0()
            .top(px(if reduced { 0. } else { 4. * (1. - progress) }))
            .opacity(progress)
            .child(row)
            .into_any_element()
    }

    pub(super) fn restore(&mut self, ids: &[Uuid], reduce_motion: bool) {
        let now = Instant::now();
        for id in ids {
            self.exits.remove(id);
            self.returning.insert(*id, (now, reduce_motion));
        }
    }

    pub(super) fn overlay(&self, now: Instant, window: &Window) -> Option<impl IntoElement> {
        if self.exits.is_empty() && self.returning.is_empty() {
            return None;
        }
        window.request_animation_frame();
        let mut rows: Vec<_> = self
            .exits
            .values()
            .filter_map(|exit| Some((exit.dust.clone()?, seconds(now, exit.started))))
            .collect();
        if rows.is_empty() {
            return None;
        }
        rows.sort_by(|(a, _), (b, _)| a.sweep_end.total_cmp(&b.sweep_end));
        Some(
            canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    for (dust, elapsed) in rows {
                        dust.paint(elapsed, window);
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}

impl App {
    pub(in crate::ui) fn animate_sidebar_exit(
        &mut self,
        ids: &[Uuid],
        deleted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ids.is_empty()
            || !window.is_visible()
            || (if self.sidebar_drawer.compact {
                !self.sidebar_drawer.open
            } else {
                self.sidebar_prefs.collapsed
            })
        {
            return;
        }
        let Some((scroll, rows)) = self.sidebar_motion.frame.as_ref() else {
            return;
        };
        let viewport = scroll.bounds().intersect(&window.visual_viewport_bounds());
        let offset = scroll.offset();
        let visible: Vec<_> = rows
            .iter()
            .filter_map(|(id, index)| {
                if !ids.contains(id) {
                    return None;
                }
                let mut bounds = scroll.bounds_for_item(*index)?;
                bounds.origin += offset;
                let visible = bounds.intersect(&viewport);
                (visible.size.width >= px(1.) && visible.size.height >= px(1.))
                    .then_some((*id, bounds, visible))
            })
            .collect();
        let reduced = cx.reduce_motion();
        let particles =
            deleted && !reduced && visible.len() <= MAX_DUST_ROWS && !window.has_active_dialog(cx);
        let dust_clip = visible
            .iter()
            .map(|(_, _, bounds)| *bounds)
            .reduce(|a, b| a.union(&b))
            .map(|area| {
                Bounds::from_corners(
                    area.origin - point(px(4.), px(64.)),
                    area.bottom_right() + point(px(80.), px(14.)),
                )
                .intersect(&viewport)
            });
        let mut prepared = Vec::with_capacity(visible.len());
        let front = self
            .page
            .is_none()
            .then(|| self.focused_session(cx))
            .flatten();
        for (index, (id, bounds, visible)) in visible.into_iter().enumerate() {
            let Some(session) = self
                .controller
                .snapshot
                .sessions
                .iter()
                .find(|session| session.id == id)
            else {
                continue;
            };
            let status = self.session_row_status(session);
            let gone = RowCache::for_session(session, status)
                .gone_label(now_ms())
                .is_some();
            let selected =
                front == Some(id) || (self.page.is_none() && self.session_in_panes(id, cx));
            let art = RowArt {
                status,
                gone,
                mark: if status != SessionStatus::Idle {
                    Some(palette::status_color(status, cx))
                } else {
                    session.unread.then_some(cx.theme().info)
                },
                foreground: if selected {
                    cx.theme().sidebar_accent_foreground
                } else {
                    cx.theme().sidebar_foreground
                },
                background: selected.then_some(cx.theme().sidebar_accent),
            };
            let dust = dust_clip
                .filter(|_| particles)
                .and_then(|dust_clip| {
                    Dust::new(
                        session,
                        &art,
                        ClippedRow {
                            bounds,
                            visible,
                            dust_clip,
                        },
                        index,
                        window.scale_factor(),
                    )
                })
                .map(Rc::new);
            prepared.push((id, session.clone(), art, dust));
        }
        let now = Instant::now();
        for (id, session, art, dust) in prepared {
            self.sidebar_motion.exits.insert(
                id,
                Exit {
                    session,
                    art,
                    reduced,
                    dust,
                    started: now,
                },
            );
        }
    }
}

struct Exit {
    session: Session,
    art: RowArt,
    reduced: bool,
    dust: Option<Rc<Dust>>,
    started: Instant,
}

impl Exit {
    fn height(&self, now: Instant) -> f32 {
        let elapsed = seconds(now, self.started);
        let (hold, collapse) = self
            .dust
            .as_ref()
            .map_or((FADE, if self.reduced { 0. } else { 0.180 }), |dust| {
                (dust.sweep_end, 0.200)
            });
        remaining_height(elapsed, hold, collapse)
    }

    fn alive(&self, now: Instant) -> bool {
        self.height(now) > 0.
            || self
                .dust
                .as_ref()
                .is_some_and(|dust| seconds(now, self.started) < dust.sweep_end + LIFE * 1.2)
    }

    fn element(&self, now: Instant, cx: &gpui_kit::App) -> Div {
        let mut slot = div()
            .w_full()
            .flex_shrink_0()
            .h(SIDEBAR_ROW_HEIGHT * self.height(now))
            .overflow_hidden();
        if self.dust.is_none() {
            let elapsed = seconds(now, self.started);
            let progress = if self.reduced {
                (elapsed / FADE).clamp(0., 1.)
            } else {
                ease_out(elapsed / FADE)
            };
            if progress < 1. {
                slot = slot.child(
                    self.art
                        .row(&self.session, cx)
                        .relative()
                        .left(px(if self.reduced { 0. } else { -12. * progress }))
                        .opacity(1. - progress),
                );
            }
        }
        slot
    }
}

struct RowArt {
    status: SessionStatus,
    gone: bool,
    mark: Option<Hsla>,
    foreground: Hsla,
    background: Option<Hsla>,
}

impl RowArt {
    fn row(&self, session: &Session, cx: &gpui_kit::App) -> Div {
        div()
            .h(SIDEBAR_ROW_HEIGHT)
            .flex()
            .w_full()
            .items_center()
            .gap(SIDEBAR_ROW_GAP)
            .px(px(6.))
            .rounded(px(8.))
            .when_some(self.background, |row, bg| row.bg(bg))
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(self.foreground)
            .child(
                div()
                    .size(SIDEBAR_ICON_SIZE)
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(if self.gone { 0.4 } else { 1. })
                    .child(palette::session_mark(
                        session.harness,
                        px(14.),
                        self.gone,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(session.title.clone()),
            )
            .child(status_mark(self.status, false, cx).when(
                session.unread && self.status == SessionStatus::Idle,
                |mark| mark.child(div().size(px(6.)).rounded_full().bg(cx.theme().info)),
            ))
    }
}

fn seconds(now: Instant, start: Instant) -> f32 {
    now.saturating_duration_since(start).as_secs_f32()
}

fn ease_out(progress: f32) -> f32 {
    gpui_kit::base::animation::cubic_bezier(0.22, 1., 0.36, 1.)(progress.clamp(0., 1.))
}

fn remaining_height(time: f32, hold: f32, collapse: f32) -> f32 {
    if time < hold {
        1.
    } else if time >= hold + collapse {
        0.
    } else {
        let progress = ((time - hold) / collapse).clamp(0., 1.);
        1. - gpui_kit::base::animation::cubic_bezier(0.2, 0.8, 0.2, 1.)(progress)
    }
}

struct Dust {
    clip: Bounds<Pixels>,
    sweep_end: f32,
    step: f32,
    particles: Vec<Particle>,
}

struct ClippedRow {
    bounds: Bounds<Pixels>,
    visible: Bounds<Pixels>,
    dust_clip: Bounds<Pixels>,
}

struct Particle {
    origin: Point<f32>,
    velocity: Point<f32>,
    lift: f32,
    phase: f32,
    delay: f32,
    life: f32,
    color: Hsla,
    big: bool,
}

impl Particle {
    fn sample(&self, elapsed: f32, step: f32) -> Option<(Bounds<Pixels>, Hsla)> {
        let age = (elapsed - self.delay).max(0.);
        let progress = age / self.life;
        if progress >= 1. {
            return None;
        }
        let x = self.origin.x
            + self.velocity.x * age
            + (self.phase + age * 9.).sin() * f32::from(px(3.)) * progress;
        let y = self.origin.y + self.velocity.y * age + self.lift * age * age;
        let side = gpui_kit::px(step * if self.big && age > 0. { 1.5 } else { 1. });
        let bounds = Bounds::new(point(gpui_kit::px(x), gpui_kit::px(y)), size(side, side));
        let color = Hsla {
            a: self.color.a * (1. - progress).powf(1.8),
            ..self.color
        };
        Some((bounds, color))
    }
}

impl Dust {
    fn new(
        session: &Session,
        art: &RowArt,
        row: ClippedRow,
        index: usize,
        scale: f32,
    ) -> Option<Self> {
        let ClippedRow {
            bounds,
            visible,
            dust_clip,
        } = row;
        let scale = scale.clamp(1., 3.);
        // Keep enough samples for glyph edges while bounding filled-row paint work.
        let step = if art.background.is_some() {
            scale.ceil() as usize
        } else {
            1
        };
        let bitmap = rasterize(session, art, bounds.size, scale)?;
        let start_x = (f32::from(visible.origin.x - bounds.origin.x) * scale).ceil() as usize;
        let start_y = (f32::from(visible.origin.y - bounds.origin.y) * scale).ceil() as usize;
        let end_x = ((f32::from(visible.right() - bounds.origin.x) * scale).floor() as usize)
            .min(bitmap.width() as usize);
        let end_y = ((f32::from(visible.bottom() - bounds.origin.y) * scale).floor() as usize)
            .min(bitmap.height() as usize);
        let mut particles = Vec::new();
        let mut random = u64::from_le_bytes(session.id.as_bytes()[..8].try_into().ok()?) | 1;
        for y in (start_y..end_y).step_by(step) {
            for x in (start_x..end_x).step_by(step) {
                let pixel = bitmap.pixels()[y * bitmap.width() as usize + x].demultiply();
                if pixel.alpha() < 6 {
                    continue;
                }
                let fx = (x - start_x) as f32 / (end_x - start_x) as f32;
                let fy = (y - start_y) as f32 / (end_y - start_y) as f32;
                let origin = point(
                    f32::from(bounds.origin.x) + x as f32 / scale,
                    f32::from(bounds.origin.y) + y as f32 / scale,
                );
                let color = Rgba {
                    r: pixel.red() as f32 / 255.,
                    g: pixel.green() as f32 / 255.,
                    b: pixel.blue() as f32 / 255.,
                    a: pixel.alpha() as f32 / 255.,
                }
                .into();
                let mut unit = || {
                    random ^= random << 13;
                    random ^= random >> 7;
                    random ^= random << 17;
                    (random as u32) as f32 / u32::MAX as f32
                };
                particles.push(Particle {
                    origin,
                    velocity: point(
                        f32::from(px(22. + 78. * unit())),
                        -f32::from(px(8. + 40. * unit())),
                    ),
                    lift: -f32::from(px(20. + 70. * unit())),
                    phase: unit() * std::f32::consts::TAU,
                    delay: index as f32 * STAGGER
                        + (fx * 0.88 + (1. - fy) * 0.12) * SWEEP
                        + unit() * JITTER,
                    life: LIFE * (0.7 + unit() * 0.5),
                    big: scale >= 2. && unit() < 0.35,
                    color,
                });
            }
        }
        if particles.is_empty() {
            return None;
        }
        Some(Self {
            clip: dust_clip,
            sweep_end: index as f32 * STAGGER + SWEEP + JITTER,
            step: step as f32 / scale,
            particles,
        })
    }

    fn paint(&self, elapsed: f32, window: &mut Window) {
        window.with_content_mask(Some(ContentMask { bounds: self.clip }), |window| {
            for (bounds, color) in self
                .particles
                .iter()
                .filter_map(|particle| particle.sample(elapsed, self.step))
            {
                window.paint_quad(fill(bounds, color));
            }
        });
    }
}

fn rasterize(
    session: &Session,
    art: &RowArt,
    size: Size<Pixels>,
    scale: f32,
) -> Option<tiny_skia::Pixmap> {
    let (width, height) = (f32::from(size.width), f32::from(size.height));
    let title_x = f32::from(px(if session.pinned { 30. } else { 54. }));
    let end = width - f32::from(px(22.));
    let foreground = color_hex(art.foreground);
    let text = session
        .title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let bg = art.background.map_or_else(String::new, |bg| {
        format!(
            r#"<rect width="{width}" height="{height}" rx="{}" fill="{}" fill-opacity="{}"/>"#,
            f32::from(px(8.)),
            color_hex(bg),
            bg.a
        )
    });
    let icon = {
        let (path, _) = palette::harness_icon_path(session.harness);
        let file = crate::assets::AppAssets.load(path).ok()??;
        let file = std::str::from_utf8(&file).ok()?;
        let inner = file.split_once('>')?.1.rsplit_once("</svg>")?.0;
        let opacity = if art.gone { 0.4 } else { 1. };
        format!(
            r#"<svg x="{}" y="{}" width="{}" height="{}" color="{foreground}" opacity="{opacity}" viewBox="0 0 24 24">{inner}</svg>"#,
            title_x - f32::from(px(23.)),
            (height - f32::from(px(14.))) / 2.,
            f32::from(px(14.)),
            f32::from(px(14.))
        )
    };
    let dot = art.mark.map_or_else(String::new, |color| {
        format!(
            r#"<circle cx="{}" cy="{}" r="{}" fill="{}"/>"#,
            width - f32::from(px(14.)),
            height / 2.,
            f32::from(px(3.)),
            color_hex(color)
        )
    });
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}">{bg}{icon}{dot}<defs><clipPath id="title"><rect x="{title_x}" width="{}" height="{height}"/></clipPath></defs><text x="{title_x}" y="{}" clip-path="url(#title)" font-family="Inter, sans-serif" font-size="{}" fill="{foreground}">{text}</text></svg>"#,
        (end - title_x).max(0.),
        height / 2. + f32::from(px(4.5)),
        f32::from(px(13.))
    );
    let options = usvg::Options {
        fontdb: crate::assets::VECTOR_FONTS.clone(),
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_str(&svg, &options).ok()?;
    let mut image = tiny_skia::Pixmap::new(
        (width * scale).ceil() as u32,
        (height * scale).ceil() as u32,
    )?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut image.as_mut(),
    );
    Some(image)
}

fn color_hex(color: Hsla) -> String {
    let rgba: Rgba = color.into();
    let byte = |value: f32| (value * 255.).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        byte(rgba.r),
        byte(rgba.g),
        byte(rgba.b)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn vector_row_provides_samples_from_the_icon_and_title() {
        let mut store = fastvibe_core::session::SessionStore::default();
        let session = store.create(Uuid::new_v4(), HarnessId::Codex, PathBuf::new());
        let art = RowArt {
            status: SessionStatus::Idle,
            gone: false,
            mark: None,
            foreground: hsla(0., 0., 0.2, 1.),
            background: None,
        };
        let bitmap = rasterize(session, &art, size(px(272.), SIDEBAR_ROW_HEIGHT), 1.).unwrap();
        let icons_and_glyphs = |left: usize, right: usize| {
            bitmap
                .pixels()
                .chunks_exact(bitmap.width() as usize)
                .any(|row| row[left..right].iter().any(|pixel| pixel.alpha() > 20))
        };
        assert!(icons_and_glyphs(31, 50));
        assert!(icons_and_glyphs(59, 138));
        assert!(!icons_and_glyphs(1, 10));
    }

    #[::core::prelude::v1::test]
    fn retirement_keeps_the_slot_until_the_sweep_or_fade_finishes() {
        let sweep = 2. * STAGGER + SWEEP + JITTER;
        assert_eq!(remaining_height(sweep - 0.001, sweep, 0.2), 1.);
        assert!((0.0..1.0).contains(&remaining_height(sweep + 0.1, sweep, 0.2)));
        assert_eq!(remaining_height(sweep + 0.21, sweep, 0.2), 0.);
        assert_eq!(remaining_height(FADE - 0.001, FADE, 0.), 1.);
        assert_eq!(remaining_height(FADE, FADE, 0.), 0.);
    }

    #[::core::prelude::v1::test]
    fn particles_hold_their_original_position_then_drift_and_fade() {
        let particle = Particle {
            origin: point(10., 20.),
            velocity: point(60., -20.),
            lift: -35.,
            phase: 0.,
            delay: 0.3,
            life: 0.5,
            color: hsla(0.1, 0.5, 0.6, 0.8),
            big: false,
        };
        let (before, color) = particle.sample(0.29, 1.).unwrap();
        assert_eq!(before.origin, point(gpui_kit::px(10.), gpui_kit::px(20.)));
        assert_eq!(color.a, particle.color.a);
        let (after, color) = particle.sample(0.5, 1.).unwrap();
        assert!(after.origin.x > before.origin.x && after.origin.y < before.origin.y);
        assert!(color.a < particle.color.a);
        assert!(particle.sample(0.81, 1.).is_none());
    }
}
